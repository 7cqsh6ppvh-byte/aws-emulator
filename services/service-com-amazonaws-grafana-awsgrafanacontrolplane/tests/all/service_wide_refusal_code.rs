// SPDX-License-Identifier: CC0-1.0

//! WHICH error code this service refuses a value it read OUTSIDE the request body with,
//! asked of operations whose models declare different error sets, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the refusal rendering and — for the rows that are served — the handler
//! and the persisted state, the same path a client takes.
//!
//! THE RULE UNDER TEST: a value the request carries outside its body (an `@httpLabel` path
//! segment, an `@httpQuery` parameter) is refused by the layer that READ it, ahead of the
//! code that owns one operation's errors, so the refusal carries the `ValidationException`
//! this SERVICE's model declares, at HTTP 400, with the member's own constraint — the same
//! status and the same code whichever operation the request addressed.
//!
//! An operation's own `errors` list is not an exhaustive statement of what its endpoint
//! answers, and this model shows it: of its twenty-five operations, two list no
//! `ValidationException` (`smithy_query(query="digest")`) —
//! `DescribeWorkspaceConfiguration`, whose only declared client error is
//! `ResourceNotFoundException`, and `ListWorkspaces`, which lists no client error at all
//! while binding a `maxResults` the model bounds by `@range(min: 1, max: 100)` and taking a
//! `nextToken` it has to refuse when it issued none. Both are refused in the same code as
//! the twenty-three that do list it.
//!
//! The rows span what the rule generalises over: the operation (both whose list omits the
//! shape, and three that declare it), the HTTP method, the binding the refused value
//! travelled in (a path label, a query parameter), the constraint class it broke (a
//! `@pattern`, each side of a `@range`) and the way the pattern was failed (prefix, length
//! either side, character class, case).
//!
//! The second test is the other half of that rule: an operation whose list omits the shape
//! still answers the errors its list DOES declare, and still serves the values its model
//! admits — so the 400 above is about the value the request carried, not about the
//! operation that was addressed.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The code this service refuses a value it read outside the request body with. Source:
/// `smithy_query(query="shape", shape="ValidationException")` — `@error("client")`,
/// `@httpError(400)`.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The code and sentence the request validator refuses a BODY with — neither of which a
/// value read outside the body may be answered with. Recorded behaviour, pinned by
/// `request_body_refusals`.
const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// `WorkspaceId`'s pattern, from `smithy_query(query="operation",
/// operation="DescribeWorkspaceConfiguration")`: `workspaceId` is `@required`, `@httpLabel`
/// and `@pattern("^g-[0-9a-f]{10}$")`. Spelled out here, so the sentence is checked against
/// the MODEL's pattern rather than against whatever the implementation carries.
const WORKSPACE_ID_PATTERN: &str = "^g-[0-9a-f]{10}$";

/// The published bounds of `ListWorkspaces$maxResults`. Source:
/// `smithy_query(query="operation", operation="ListWorkspaces")` — `maxResults` is
/// `@httpQuery("maxResults")` with `@range(min: 1, max: 100)`.
const MAX_RESULTS_MIN: i64 = 1;
const MAX_RESULTS_MAX: i64 = 100;

/// A SigV4 credential scope naming this service; it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The refusal's `message`, or the empty string when the answer carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "grafana.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// Whether the addressed operation's OWN `errors` list declares `ValidationException`,
/// which is what each row varies and what the refusal must not depend on.
#[derive(Debug, Clone, Copy)]
enum Declares {
    /// The list omits it: `DescribeWorkspaceConfiguration`, `ListWorkspaces`.
    No,
    /// The list declares it, as it does on twenty-three of the twenty-five operations.
    Yes,
}

/// What the refusal's message must state.
#[derive(Debug, Clone, Copy)]
enum Stated {
    /// This service's own sentence for a `@pattern` violation: the member and the pattern,
    /// with no part of the rejected value.
    WorkspaceIdPattern,
    /// The framework's clause for every other class, which names the member at fault.
    Member(&'static str),
}

/// One case: what it is, whether the operation's list declares the code, the request, and
/// what the refusal must say.
struct Row {
    case: String,
    declares: Declares,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    stated: Stated,
}

/// The ways a value fails `^g-[0-9a-f]{10}$`: the prefix, the length on either side, the
/// character class and the case.
fn malformed_workspace_ids() -> [(&'static str, &'static str); 6] {
    [
        ("no g- prefix at all", "not-a-workspace"),
        ("the prefix and no hex digits", "g-"),
        ("one hex digit too few", "g-012345678"),
        ("one hex digit too many", "g-0123456789a"),
        ("digits outside the hex range", "g-0123456xyz"),
        ("upper-case hex digits", "g-ABCDEF0123"),
    ]
}

/// Every case: each operation that carries a `workspaceId` path label crossed with each way
/// of failing its pattern, plus `ListWorkspaces` on either side of its `maxResults` range.
fn rows() -> Vec<Row> {
    // (operation, whether its own errors list declares the code, method, path suffix, body)
    let labelled: [(&str, Declares, &str, &str, Option<Value>); 4] = [
        (
            "DescribeWorkspaceConfiguration",
            Declares::No,
            "GET",
            "/configuration",
            None,
        ),
        ("DescribeWorkspace", Declares::Yes, "GET", "", None),
        (
            "UpdateWorkspaceConfiguration",
            Declares::Yes,
            "PUT",
            "/configuration",
            Some(json!({"configuration": "{}"})),
        ),
        ("DeleteWorkspace", Declares::Yes, "DELETE", "", None),
    ];

    let mut rows = Vec::new();
    for (operation, declares, method, suffix, body) in labelled {
        for (how, id) in malformed_workspace_ids() {
            rows.push(Row {
                case: format!("{operation} with {how}"),
                declares,
                method,
                uri: format!("/workspaces/{id}{suffix}"),
                body: body.clone(),
                stated: Stated::WorkspaceIdPattern,
            });
        }
    }
    for (how, max_results) in [
        ("one below the range minimum", MAX_RESULTS_MIN - 1),
        ("one past the range maximum", MAX_RESULTS_MAX + 1),
    ] {
        rows.push(Row {
            case: format!("ListWorkspaces with a maxResults {how}"),
            declares: Declares::No,
            method: "GET",
            uri: format!("/workspaces?maxResults={max_results}"),
            body: None,
            stated: Stated::Member("maxResults"),
        });
    }
    rows
}

/// THE RULE: a value read outside the request body is refused with HTTP 400 and the
/// `ValidationException` this service's model declares, stating the member's own
/// constraint — whether or not the addressed operation's own `errors` list declares that
/// shape.
#[tokio::test]
async fn a_value_read_outside_the_body_is_refused_in_the_same_code_on_every_operation() {
    let pattern_sentence =
        format!("The workspaceId should satisfy the pattern {WORKSPACE_ID_PATTERN}.");
    let router = emulator();

    for row in rows() {
        let Row {
            case,
            declares,
            method,
            uri,
            body,
            stated,
        } = row;
        let refused = call(&router, method, &uri, body).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?} (its own errors list declares the code: {declares:?}): expected \
             HTTP 400, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            VALIDATION_EXCEPTION,
            "case {case:?} (its own errors list declares the code: {declares:?}): the code is \
             the service's, so it must be {VALIDATION_EXCEPTION} here too, got {:?}",
            refused.body
        );
        match stated {
            Stated::WorkspaceIdPattern => assert_eq!(
                refused.message(),
                pattern_sentence,
                "case {case:?}: expected {pattern_sentence:?}, got {:?}",
                refused.message()
            ),
            Stated::Member(member) => assert!(
                refused.message().contains(member) && refused.message() != INVALID_REQUEST_BODY,
                "case {case:?}: the refusal must state the member {member:?}'s own \
                 requirement, not the body validator's sentence, got {:?}",
                refused.message()
            ),
        }
    }
}

/// The other half of the same rule: an operation whose own `errors` list omits
/// `ValidationException` still answers the errors that list DOES declare, and still serves
/// a value its model admits. The 400 above is about the value the request carried.
#[tokio::test]
async fn an_operation_whose_list_omits_the_code_still_answers_what_its_list_declares() {
    let router = emulator();
    let account = ::engine::emulator_account_id();

    // Ids the pattern admits that nothing minted — the two ends of the hex range the
    // pattern publishes and an ordinary value between them — are the operation's own
    // modelled `ResourceNotFoundException`, not a refusal of the value.
    for id in ["g-0000000000", "g-ffffffffff", "g-0123456789"] {
        let unknown = call(&router, "GET", &format!("/workspaces/{id}/configuration"), None).await;
        let expected = format!("Workspace with id={id} of account={account} does not exist.");
        assert_eq!(
            (unknown.status, unknown.error_code()),
            (404, "ResourceNotFoundException"),
            "case {id:?}: a well-formed id that names no workspace is the operation's own \
             declared error, got {} with {:?}",
            unknown.status,
            unknown.body
        );
        assert_eq!(
            unknown.message(),
            expected,
            "case {id:?}: expected {expected:?}, got {:?}",
            unknown.message()
        );
    }

    // A workspace the create stored, read back through the same operation: the document it
    // was created with comes back, so the refusals above are about the value and not about
    // an operation that cannot answer.
    let configuration = json!({"plugins": {"pluginAdminEnabled": true}}).to_string();
    let created = call(
        &router,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "SERVICE_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
            "configuration": configuration,
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the fixture create must succeed, got {} with {:?}",
        created.status, created.body
    );
    let id = created.body["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateWorkspace must answer an id: {:?}", created.body))
        .to_string();

    let served = call(
        &router,
        "GET",
        &format!("/workspaces/{id}/configuration"),
        None,
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case {id:?}: a workspace this emulator minted must be served, got {} with {:?}",
        served.status, served.body
    );
    assert_eq!(
        served.body["configuration"].as_str().unwrap_or_default(),
        configuration,
        "case {id:?}: expected the document the create stored, got {:?}",
        served.body
    );

    // `ListWorkspaces`, which declares no client error at all, serves both published bounds
    // of the `maxResults` the rows above refuse one past.
    for max_results in [MAX_RESULTS_MIN, MAX_RESULTS_MAX] {
        let listed = call(
            &router,
            "GET",
            &format!("/workspaces?maxResults={max_results}"),
            None,
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "case maxResults={max_results}: a published bound of the range must be served, \
             got {} with {:?}",
            listed.status, listed.body
        );
        let workspaces = listed.body["workspaces"]
            .as_array()
            .unwrap_or_else(|| panic!("ListWorkspaces must answer an array: {:?}", listed.body));
        assert_eq!(
            workspaces.len(),
            1,
            "case maxResults={max_results}: expected the one minted workspace, got {:?}",
            listed.body
        );
    }
}
