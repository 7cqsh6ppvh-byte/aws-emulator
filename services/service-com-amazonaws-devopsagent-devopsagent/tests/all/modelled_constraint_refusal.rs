// SPDX-License-Identifier: CC0-1.0

//! What this service answers a request that breaks a constraint the MODEL declares.
//!
//! `ValidationException` is a common error of every operation of this service, and the
//! model gives it a required `message` plus a `fieldList` of
//! `ValidationExceptionField {path, message}`, whose `path` is documented as "a JSONPointer
//! expression to the structure member whose value failed to satisfy the modeled
//! constraints" (`smithy_query(query="shape", shape="ValidationException")` /
//! `ValidationExceptionField`).
//!
//! The rules under test:
//!
//! 1. Such a request is refused HTTP 400 `ValidationException` whose `message` is the
//!    envelope `<N> validation error(s) detected. ` over one clause per violation, and
//!    whose `fieldList` carries one entry per violation: the member's JSON pointer, and
//!    that same clause.
//! 2. A clause names the member as a JSON pointer — leading slash, for a member bound to
//!    the URI or the query string exactly as for one read from the body — and the
//!    requirement the value failed:
//!    `Member must satisfy regular expression pattern: <the modelled pattern>` for a
//!    `@pattern`, `Member must have length between <min> and <max>, inclusive` for a
//!    `@length` the model bounds on both sides, `Member must be between <min> and <max>,
//!    inclusive` / `Member must be greater than or equal to <min>` for a `@range` bounded
//!    on both sides / on one, `Member must not be null` for an absent `@required` member.
//! 3. A `@length` clause states the LENGTH the check counted in front of the member
//!    (`Value with length <n> at '<pointer>' …`); every other class states nothing of the
//!    value. The submitted value itself is never echoed, so the refusal is sized by the
//!    model rather than by the request.
//! 4. A request the model ACCEPTS is not refused: it reaches the operation, which decides
//!    it from the store.
//!
//! The table spans the class rather than one recorded row: the rows differ along the
//! operation, the member, the constraint class, where the member is bound (a URI label, the
//! greedy `{path+}` label, a query parameter, a body member), the bounds the model declares
//! for it, and the size and character class of the submitted value.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is how
/// the router resolves which service claims a request. Signature verification is switched
/// off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// `ResourceId`, which `assetId` and `executionId` target: 1..128 characters of
/// `^[a-zA-Z0-9_.-]+$` (`smithy_query(query="shape", shape="ResourceId")`).
const RESOURCE_ID_PATTERN: &str = "^[a-zA-Z0-9_.-]+$";
const RESOURCE_ID_MIN: usize = 1;
const RESOURCE_ID_MAX: usize = 128;

/// `AssetFilePath`, which the greedy `{path+}` label targets: 1..512 characters of
/// `^[a-zA-Z0-9_./ ()-]+$` (`smithy_query(query="shape", shape="AssetFilePath")`).
const ASSET_FILE_PATH_PATTERN: &str = "^[a-zA-Z0-9_./ ()-]+$";
const ASSET_FILE_PATH_MIN: usize = 1;
const ASSET_FILE_PATH_MAX: usize = 512;

/// `AgentSpaceIdentifier`, which the asset plane's `agentSpaceId` targets: 1..2048
/// characters and no `@pattern`
/// (`smithy_query(query="shape", shape="AgentSpaceIdentifier")`).
const AGENT_SPACE_IDENTIFIER_MIN: usize = 1;
const AGENT_SPACE_IDENTIFIER_MAX: usize = 2048;

/// `AgentSpaceId`, which the agent plane's `agentSpaceId` targets: `^[a-zA-Z0-9-]{1,64}$`
/// and no `@length` at all, so its length is stated BY the pattern
/// (`smithy_query(query="shape", shape="AgentSpaceId")`).
const AGENT_SPACE_ID_PATTERN: &str = "^[a-zA-Z0-9-]{1,64}$";
const AGENT_SPACE_ID_MAX: usize = 64;

/// `GetAsset$assetVersion`: an `@httpQuery` integer whose `@range` carries a minimum only
/// (`smithy_query(query="operation", operation="GetAsset")`).
const ASSET_VERSION_MIN: i64 = 1;

/// `ListChats$maxResults`: an `@httpQuery` integer whose `@range` carries both bounds, and
/// a maximum of 20 rather than the 100 this service's other pages take
/// (`smithy_query(query="operation", operation="ListChats")`).
const LIST_CHATS_MAX_RESULTS_MIN: i64 = 1;
const LIST_CHATS_MAX_RESULTS_MAX: i64 = 20;

/// The page-size `@range` every other paged operation of this service declares, whether it
/// names the member `maxResults` in the query string or `limit` in the body
/// (`smithy_query(query="operation", operation="ListAssetFiles,ListAssetTypes,ListAssets,
/// ListGoals,ListJournalRecords")`).
const PAGE_SIZE_MIN: i64 = 1;
const PAGE_SIZE_MAX: i64 = 100;

/// A page size past [`PAGE_SIZE_MAX`], and one below [`PAGE_SIZE_MIN`]. Neither digit
/// string occurs in the interval sentence the refusal states, so a row submitting one can
/// assert the value is not echoed back.
const PAGE_SIZE_ABOVE: i64 = 142;
const PAGE_SIZE_BELOW: i64 = -6;

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine),
    );
    router
}

/// One answer as it came off the wire.
struct Answer {
    status: u16,
    /// The error shape `x-amzn-errortype` names (restJson1's error code), falling back to
    /// the body's `__type`; empty on a success.
    error_type: String,
    body: Value,
    /// The response body as text, for the one assertion that is about what is NOT in it.
    text: String,
}

impl Answer {
    /// The `message` of an error answer.
    fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("<no message>")
    }

    /// The `fieldList` entries as `(path, message)` pairs, or `None` when the answer
    /// carries no list at all.
    fn field_list(&self) -> Option<Vec<(String, String)>> {
        Some(
            self.body
                .get("fieldList")?
                .as_array()?
                .iter()
                .map(|entry| {
                    (
                        entry["path"].as_str().unwrap_or_default().to_string(),
                        entry["message"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect(),
        )
    }
}

/// Send one request and return what came back.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|e| panic!("response body is not JSON ({e}): {text}"))
    };
    let error_type = if header.is_empty() {
        parsed
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    } else {
        header
    };
    // Either source may carry a `namespace#Shape` or a trailing `:` — the shape name is
    // what names the error.
    let error_type = error_type
        .split(['#', ':'])
        .find(|part| !part.is_empty() && part.contains("Exception"))
        .unwrap_or_default()
        .to_string();
    Answer {
        status,
        error_type,
        body: parsed,
        text,
    }
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(
        answer.status, 201,
        "case {name:?}: expected 201, got {} with {}",
        answer.status, answer.body
    );
    answer.body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {}", answer.body))
        .to_string()
}

/// The clause a `@pattern` violation states: the member and the expression, and nothing of
/// the value that missed it.
fn pattern_clause(pointer: &str, pattern: &str) -> String {
    format!(
        "Value at '{pointer}' failed to satisfy constraint: Member must satisfy regular \
         expression pattern: {pattern}"
    )
}

/// The clause a `@length` violation states: the length the check counted, the member, and
/// the whole interval the model declares.
fn length_clause(pointer: &str, length: usize, min: usize, max: usize) -> String {
    format!(
        "Value with length {length} at '{pointer}' failed to satisfy constraint: Member must \
         have length between {min} and {max}, inclusive"
    )
}

/// The clause an absent `@required` member states.
fn absent_clause(pointer: &str) -> String {
    format!("Value at '{pointer}' failed to satisfy constraint: Member must not be null")
}

/// The clause a `@range` violation states when the model bounds the member on one side
/// only: the bound it declares, and nothing of the value that missed it.
fn range_minimum_clause(pointer: &str, min: i64) -> String {
    format!(
        "Value at '{pointer}' failed to satisfy constraint: Member must be greater than or \
         equal to {min}"
    )
}

/// The clause a `@range` violation states when the model bounds the member on both sides:
/// the whole interval, whichever side the value fell outside.
fn range_interval_clause(pointer: &str, min: i64, max: i64) -> String {
    format!(
        "Value at '{pointer}' failed to satisfy constraint: Member must be between {min} and \
         {max}, inclusive"
    )
}

/// The envelope sentence over a refusal's clauses.
fn envelope(clauses: &[String]) -> String {
    match clauses {
        [one] => format!("1 validation error detected. {one}"),
        many => format!(
            "{} validation errors detected. {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// One request refused for breaking exactly one modelled constraint.
struct Row {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    /// The value the request submitted for the refused member, which the refusal must not
    /// echo.
    submitted: String,
    /// The clause the refusal states about it.
    clause: String,
}

/// Every row of the class: one request per (operation, member, constraint class) the
/// boundary refuses.
fn rows() -> Vec<Row> {
    // A path of 513 characters: one past `AssetFilePath`'s maximum, built from characters
    // the pattern admits (including the separator), so the LENGTH is the only rule it
    // breaks.
    let long_path = format!("{}/{}", "a".repeat(500), "b".repeat(12));
    // One past `ResourceId`'s maximum, in characters its pattern admits.
    let long_id = "a".repeat(RESOURCE_ID_MAX + 1);
    // One past the length `AgentSpaceId`'s pattern states, in characters it admits.
    let long_space_id = "s".repeat(AGENT_SPACE_ID_MAX + 1);
    // One past `AgentSpaceIdentifier`'s maximum. That shape declares no pattern, so a
    // value of any characters breaks the length alone.
    let long_identifier = "p".repeat(AGENT_SPACE_IDENTIFIER_MAX + 1);

    vec![
        Row {
            case: "DeleteAssetFile: a greedy path one character past its length",
            method: "DELETE",
            uri: format!("/asset/agent-space/as-1/assets/asset-1/files/{long_path}"),
            body: None,
            submitted: long_path.clone(),
            clause: length_clause(
                "/path",
                long_path.chars().count(),
                ASSET_FILE_PATH_MIN,
                ASSET_FILE_PATH_MAX,
            ),
        },
        Row {
            case: "DeleteAssetFile: a greedy path outside its pattern",
            method: "DELETE",
            uri: "/asset/agent-space/as-1/assets/asset-1/files/notes/bad%40path.md".to_string(),
            body: None,
            submitted: "bad@path.md".to_string(),
            clause: pattern_clause("/path", ASSET_FILE_PATH_PATTERN),
        },
        Row {
            case: "DeleteAssetFile: an agent space identifier past its length",
            method: "DELETE",
            uri: format!("/asset/agent-space/{long_identifier}/assets/asset-1/files/notes.md"),
            body: None,
            submitted: long_identifier.clone(),
            clause: length_clause(
                "/agentSpaceId",
                long_identifier.chars().count(),
                AGENT_SPACE_IDENTIFIER_MIN,
                AGENT_SPACE_IDENTIFIER_MAX,
            ),
        },
        Row {
            case: "DeleteAsset: an asset identifier outside its pattern",
            method: "DELETE",
            uri: "/asset/agent-space/as-1/assets/bad+asset$id".to_string(),
            body: None,
            submitted: "bad+asset$id".to_string(),
            clause: pattern_clause("/assetId", RESOURCE_ID_PATTERN),
        },
        Row {
            case: "DeleteAsset: an asset identifier past its length",
            method: "DELETE",
            uri: format!("/asset/agent-space/as-1/assets/{long_id}"),
            body: None,
            submitted: long_id.clone(),
            clause: length_clause(
                "/assetId",
                long_id.chars().count(),
                RESOURCE_ID_MIN,
                RESOURCE_ID_MAX,
            ),
        },
        Row {
            case: "GetAsset: an asset identifier outside its pattern",
            method: "GET",
            uri: "/asset/agent-space/as-1/assets/bad!id".to_string(),
            body: None,
            submitted: "bad!id".to_string(),
            clause: pattern_clause("/assetId", RESOURCE_ID_PATTERN),
        },
        Row {
            case: "GetAsset: an asset identifier past its length",
            method: "GET",
            uri: format!("/asset/agent-space/as-1/assets/{long_id}"),
            body: None,
            submitted: long_id.clone(),
            clause: length_clause(
                "/assetId",
                long_id.chars().count(),
                RESOURCE_ID_MIN,
                RESOURCE_ID_MAX,
            ),
        },
        Row {
            case: "ListPendingMessages: a body member outside its pattern",
            method: "POST",
            uri: "/agents/agent-space/as-1/pendingMessages".to_string(),
            body: Some(json!({"executionId": "bad*execution"})),
            submitted: "bad*execution".to_string(),
            clause: pattern_clause("/executionId", RESOURCE_ID_PATTERN),
        },
        Row {
            case: "ListPendingMessages: a body member past its length",
            method: "POST",
            uri: "/agents/agent-space/as-1/pendingMessages".to_string(),
            body: Some(json!({"executionId": long_id.clone()})),
            submitted: long_id.clone(),
            clause: length_clause(
                "/executionId",
                long_id.chars().count(),
                RESOURCE_ID_MIN,
                RESOURCE_ID_MAX,
            ),
        },
        Row {
            case: "ListPendingMessages: an absent required body member",
            method: "POST",
            uri: "/agents/agent-space/as-1/pendingMessages".to_string(),
            body: Some(json!({})),
            // Nothing was submitted for the member at all, so there is no value the
            // refusal could echo; the pointer is still what names it.
            submitted: String::new(),
            clause: absent_clause("/executionId"),
        },
        Row {
            case: "ListPendingMessages: an agent space id outside its pattern",
            method: "POST",
            uri: "/agents/agent-space/bad_space/pendingMessages".to_string(),
            body: Some(json!({"executionId": "exec-1"})),
            submitted: "bad_space".to_string(),
            clause: pattern_clause("/agentSpaceId", AGENT_SPACE_ID_PATTERN),
        },
        Row {
            // `AgentSpaceId` declares no `@length`, so a value one past the length its
            // PATTERN states breaks the pattern and is stated as the pattern.
            case: "ListPendingMessages: an agent space id one past the length its pattern states",
            method: "POST",
            uri: format!("/agents/agent-space/{long_space_id}/pendingMessages"),
            body: Some(json!({"executionId": "exec-1"})),
            submitted: long_space_id.clone(),
            clause: pattern_clause("/agentSpaceId", AGENT_SPACE_ID_PATTERN),
        },
        Row {
            case: "GetAsset: a query parameter below a one-sided range",
            method: "GET",
            uri: "/asset/agent-space/as-1/assets/asset-1?assetVersion=-7".to_string(),
            body: None,
            submitted: "-7".to_string(),
            clause: range_minimum_clause("/assetVersion", ASSET_VERSION_MIN),
        },
        Row {
            case: "ListChats: a query parameter past a two-sided range",
            method: "GET",
            uri: "/agents/agent-space/as-1/chat/list?maxResults=97".to_string(),
            body: None,
            submitted: "97".to_string(),
            clause: range_interval_clause(
                "/maxResults",
                LIST_CHATS_MAX_RESULTS_MIN,
                LIST_CHATS_MAX_RESULTS_MAX,
            ),
        },
        Row {
            case: "GetAssetContent: a query parameter below a one-sided range",
            method: "GET",
            uri: "/asset/agent-space/as-1/assets/asset-1/content?assetVersion=-9".to_string(),
            body: None,
            submitted: "-9".to_string(),
            clause: range_minimum_clause("/assetVersion", ASSET_VERSION_MIN),
        },
        Row {
            case: "GetAssetFile: a query parameter below a one-sided range",
            method: "GET",
            uri: "/asset/agent-space/as-1/assets/asset-1/files/notes.md?assetVersion=-4"
                .to_string(),
            body: None,
            submitted: "-4".to_string(),
            clause: range_minimum_clause("/assetVersion", ASSET_VERSION_MIN),
        },
        Row {
            case: "ListAssetFiles: a page size past a two-sided range",
            method: "GET",
            uri: format!(
                "/asset/agent-space/as-1/assets/asset-1/files?maxResults={PAGE_SIZE_ABOVE}"
            ),
            body: None,
            submitted: PAGE_SIZE_ABOVE.to_string(),
            clause: range_interval_clause("/maxResults", PAGE_SIZE_MIN, PAGE_SIZE_MAX),
        },
        Row {
            // Below the minimum, the sentence states the SAME interval: it is a statement
            // about the model and not about which side the value fell outside.
            case: "ListAssetTypes: a page size below a two-sided range",
            method: "GET",
            uri: format!("/asset/types?maxResults={PAGE_SIZE_BELOW}"),
            body: None,
            submitted: PAGE_SIZE_BELOW.to_string(),
            clause: range_interval_clause("/maxResults", PAGE_SIZE_MIN, PAGE_SIZE_MAX),
        },
        Row {
            case: "ListAssets: a page size past a two-sided range",
            method: "GET",
            uri: format!("/asset/agent-space/as-1/assets?maxResults={PAGE_SIZE_ABOVE}"),
            body: None,
            submitted: PAGE_SIZE_ABOVE.to_string(),
            clause: range_interval_clause("/maxResults", PAGE_SIZE_MIN, PAGE_SIZE_MAX),
        },
        Row {
            // A page size read from the BODY rather than the query string, and one the
            // model gives a `@default`: it is named by the same JSON pointer either way.
            case: "ListGoals: a body page size past a two-sided range",
            method: "POST",
            uri: "/backlog/agent-space/as-1/goals/list".to_string(),
            body: Some(json!({"limit": PAGE_SIZE_ABOVE})),
            submitted: PAGE_SIZE_ABOVE.to_string(),
            clause: range_interval_clause("/limit", PAGE_SIZE_MIN, PAGE_SIZE_MAX),
        },
        Row {
            case: "ListJournalRecords: a body page size below a two-sided range",
            method: "POST",
            uri: "/journal/agent-space/as-1/journalRecords".to_string(),
            body: Some(json!({"executionId": "exec-1", "limit": PAGE_SIZE_BELOW})),
            submitted: PAGE_SIZE_BELOW.to_string(),
            clause: range_interval_clause("/limit", PAGE_SIZE_MIN, PAGE_SIZE_MAX),
        },
    ]
}

#[tokio::test]
async fn a_modelled_constraint_refusal_states_the_clause_and_the_field_list() {
    let router = new_router();

    for row in rows() {
        let answer = call(&router, row.method, &row.uri, row.body.clone()).await;
        assert_eq!(
            answer.status, 400,
            "case {:?}: expected HTTP 400, got {} with {}",
            row.case, answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, "ValidationException",
            "case {:?}: expected ValidationException, got {:?} with {}",
            row.case, answer.error_type, answer.body
        );
        let expected = envelope(std::slice::from_ref(&row.clause));
        assert_eq!(
            answer.message(),
            expected,
            "case {:?}: expected the message {expected:?}, got {:?}",
            row.case,
            answer.message()
        );
        assert_eq!(
            answer.field_list(),
            Some(vec![(
                pointer_of(&row.clause).to_string(),
                row.clause.clone()
            )]),
            "case {:?}: expected one fieldList entry stating the clause, got {}",
            row.case,
            answer.body
        );
        if !row.submitted.is_empty() {
            assert!(
                !answer.text.contains(&row.submitted),
                "case {:?}: the refusal must not echo the submitted value, got {}",
                row.case,
                answer.text
            );
        }
    }
}

/// The pointer a clause names, read back out of it, so a row states the clause once.
fn pointer_of(clause: &str) -> &str {
    clause
        .split_once(" at '")
        .and_then(|(_, rest)| rest.split_once('\''))
        .map(|(pointer, _)| pointer)
        .unwrap_or_else(|| panic!("a clause names its member: {clause:?}"))
}

#[tokio::test]
async fn a_request_breaking_two_constraints_states_both() {
    let router = new_router();

    // The empty string breaks `ResourceId`'s minimum length AND its pattern, which admits
    // no empty value, so one member yields two violations; the agent space id beside it is
    // well formed, so both clauses are about the same member.
    let answer = call(
        &router,
        "POST",
        "/agents/agent-space/as-1/pendingMessages",
        Some(json!({"executionId": ""})),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "expected HTTP 400, got {} with {}",
        answer.status, answer.body
    );
    let expected: Vec<String> = vec![
        length_clause("/executionId", 0, RESOURCE_ID_MIN, RESOURCE_ID_MAX),
        pattern_clause("/executionId", RESOURCE_ID_PATTERN),
    ];
    let stated = answer
        .field_list()
        .unwrap_or_else(|| panic!("expected a fieldList, got {}", answer.body));
    let mut sorted: Vec<String> = stated.iter().map(|(_, message)| message.clone()).collect();
    sorted.sort();
    let mut wanted = expected.clone();
    wanted.sort();
    assert_eq!(
        sorted, wanted,
        "expected the fieldList to state both clauses, got {}",
        answer.body
    );
    for (path, _) in &stated {
        assert_eq!(
            path, "/executionId",
            "every fieldList entry names the member it is about, got {}",
            answer.body
        );
    }
    // The envelope counts the violations and joins their clauses in the order the walk
    // found them, which is the order the `fieldList` states them in.
    let in_order: Vec<String> = stated.iter().map(|(_, message)| message.clone()).collect();
    let wanted_message = envelope(&in_order);
    assert_eq!(
        answer.message(),
        wanted_message,
        "expected the message {wanted_message:?}, got {:?}",
        answer.message()
    );
    assert!(
        answer.message().starts_with("2 validation errors detected. "),
        "two violations are counted as two, got {:?}",
        answer.message()
    );
}

#[tokio::test]
async fn a_request_the_model_accepts_reaches_the_operation() {
    let router = new_router();
    let space = create_space(&router, "modelled-constraint-refusal").await;

    // A create the model accepts, read back through the implemented reader: the refusal
    // layer in front of every operation refuses nothing here, so the asset round-trips.
    let created = call(
        &router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "runbook",
            "content": {"file": {"path": "docs/present.md", "body": {"text": "step 1"}}},
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "expected 201, got {} with {}",
        created.status, created.body
    );
    let asset_id = created.body["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("no assetId in {}", created.body))
        .to_string();

    let read = call(
        &router,
        "GET",
        &format!("/asset/agent-space/{space}/assets/{asset_id}"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "expected 200, got {} with {}",
        read.status, read.body
    );
    assert_eq!(
        read.body["asset"]["assetId"].as_str(),
        Some(asset_id.as_str()),
        "expected the asset {asset_id:?} to read back, got {}",
        read.body
    );

    // Values AT the bounds the model states are accepted too, so the rows above are
    // decisions and not a blanket refusal: an agent space id of exactly the length its
    // pattern admits, and an execution id of exactly `ResourceId`'s maximum, reach the
    // operation — which answers for itself (this one is still a stub, so it says so)
    // rather than refusing the input.
    let at_the_bounds = call(
        &router,
        "POST",
        &format!("/agents/agent-space/{}/pendingMessages", "s".repeat(AGENT_SPACE_ID_MAX)),
        Some(json!({"executionId": "e".repeat(RESOURCE_ID_MAX)})),
    )
    .await;
    assert_ne!(
        at_the_bounds.error_type, "ValidationException",
        "a request at the declared bounds is not refused as invalid, got {} with {}",
        at_the_bounds.status, at_the_bounds.body
    );
}
