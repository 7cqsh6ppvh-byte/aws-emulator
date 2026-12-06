// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the identifier validation Lambda performs BEFORE it looks anything
//! up, and for the resource each refusal then NAMES.
//!
//! The rule asserted here, over a table of inputs for every operation it holds for: **an
//! identifier is read as a REQUEST before it is read as a resource, and the refusal names
//! the first thing that is wrong with it — a value that addresses no resource of this
//! endpoint is the parameter violation it is, a restriction of the API is stated as that
//! restriction, and only a well-formed identifier that resolves to nothing is a not-found,
//! which then names the resource that was really missing.** The four surfaces it is driven
//! over:
//!
//! * a `DurableExecutionArn` is ONE composite identifier of this endpoint, so an ARN naming a
//!   Region this endpoint does not serve is refused `400 InvalidParameterValueException` /
//!   `Invalid durable execution arn: '<value>'` before any lookup; a well-formed one whose
//!   FUNCTION this account does not hold at the version it names reports the missing function
//!   with the whole sentence this API date gives it ([`FUNCTION_NOT_FOUND`]); and only a
//!   handle whose function resolves reports the missing EXECUTION;
//! * a `CheckpointToken` is opaque, so a value outside the form this service mints identifies
//!   no checkpoint state of any execution and is refused as the token it is not — before the
//!   `DurableExecutionArn` beside it is resolved;
//! * `DeleteFunction` deletes the function or one published version of it, so a `Qualifier`
//!   in the ALIAS namespace is refused with AWS's restriction ([`ALIAS_DELETION_UNSUPPORTED`])
//!   whether or not the function, or that alias, exists;
//! * an alias WRITE resolves the function at the version its request named, so its not-found
//!   names the function's ARN carrying exactly that version — the unpublished version's own
//!   label included — and a `FunctionName` carrying another qualifier is refused with AWS's
//!   fixed sentence for a derived qualifier that does not match the specified one;
//! * the TAG operations address a resource by its ARN, so an `event-source-mapping` ARN this
//!   account holds no mapping for is refused naming that resource kind and the ARN the
//!   request sent, while the kinds AWS answers with its canonical sentence keep it.
//!
//! The rows differ along what each rule generalises over: which part of the composite
//! identifier names nothing, the Region token an ARN carries, the operation driven (every one
//! addressed by a `DurableExecutionArn`, all three tag operations, both alias writes), the
//! width of the token sent, the kind of qualifier (an alias name, a published version, the
//! unpublished version), the documented `FunctionName` form it is carried in, whether the
//! resource exists at all, and the resource KIND an ARN addresses. A recorded case is one row
//! of each table.
//!
//! Every row drives real HTTP requests through the router, so what is asserted is the wire
//! behaviour (status, error code, message) rather than any handler's internals, and each
//! refusal is followed by a read showing nothing was mutated.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_checkpoints::{current_token, start_execution};
use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, package_bytes, router_on, send, zip_file,
    Answer, ACCOUNT, REGION, ROLE,
};

/// Where the operations addressed by a `DurableExecutionArn` are bound
/// (`/2025-12-01/durable-executions/{DurableExecutionArn}`).
const DURABLE_EXECUTIONS_URI: &str = "/2025-12-01/durable-executions";

/// Where `CreateFunction`, `DeleteFunction`, `PublishVersion` and `CreateAlias` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the three tag operations are bound (`/2017-03-31/tags/{Resource}`).
const TAGS_URI: &str = "/2017-03-31/tags";

/// The two modelled errors every refusal in this suite carries.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The unpublished version label, as the model's `Version` pattern spells it.
const LATEST: &str = "$LATEST";

/// The WHOLE sentence the durable-execution API date answers for a function it cannot
/// resolve: it names the missing resource and nothing of the request.
const FUNCTION_NOT_FOUND: &str = "Function not found";

/// The whole sentence a `CheckpointToken` that identifies no checkpoint state is refused
/// with, which discloses neither the token nor the form a usable one has.
const INVALID_CHECKPOINT_TOKEN: &str = "Invalid checkpoint token";

/// AWS's restriction on deleting an alias through `DeleteFunction`.
const ALIAS_DELETION_UNSUPPORTED: &str = "Deletion of aliases is not currently supported.";

/// AWS's fixed sentence for a `FunctionName` whose own qualifier is not the one the request
/// specified.
const DERIVED_QUALIFIER_MISMATCH: &str =
    "The derived qualifier from the function name does not match the specified qualifier.";

/// Lambda's canonical sentence for a resource that does not exist, which the resource kinds
/// AWS gives no sentence of their own keep.
const CANONICAL_NOT_FOUND: &str = "The resource you requested does not exist.";

/// The `message` of a wire error, under either casing this model's error shapes spell it
/// (`InvalidParameterValueException$message`, `ResourceNotFoundException$Message`).
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_else(|| String::from_utf8_lossy(&answer.body).to_string())
}

/// The body of an answer, for a failing assertion to report.
fn body_of(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The unqualified ARN a function of `name` carries in this suite's Region and account.
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{name}")
}

/// A `DurableExecutionArn` in a path label that is not greedy: the slashes it carries are
/// percent-encoded exactly as an SDK encodes them.
fn in_path(arn: &str) -> String {
    arn.replace('/', "%2F")
}

/// A base64 `CheckpointToken` in a query string.
fn in_query(token: &str) -> String {
    token
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D")
}

/// Create one function and bring it to `Active`, with `extra` members merged into the
/// request.
async fn create_active(router: &MultiServiceRouter, engine: &Arc<engine::InMemoryEngine>, name: &str, extra: Value) {
    let mut request = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Code": { "ZipFile": zip_file(&package_bytes(64)) },
    });
    if let (Some(members), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
        for (member, value) in extra {
            members.insert(member.clone(), value.clone());
        }
    }
    let created = create_function(router, &request).await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must answer 201, got {} {}",
        created.status,
        body_of(&created)
    );
    make_activation_due(engine);
}

/// Which resource one row of the durable-identifier table leaves unresolvable, and so which
/// refusal the row owes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unresolvable {
    /// The value addresses no execution of this endpoint at all.
    Identifier,
    /// The FUNCTION the identifier names, at the version it names.
    Function,
    /// The execution itself, under a function this emulator holds.
    Execution,
}

/// One row: an identifier, and the resource it leaves unresolvable.
struct IdentifierRow {
    case: &'static str,
    arn: String,
    unresolvable: Unresolvable,
}

/// Every operation addressed by a `DurableExecutionArn`, and whether it models a 404 at all:
/// `CheckpointDurableExecution` and `GetDurableExecutionState` model none
/// (`smithy_query(query="operation",
/// operation="CheckpointDurableExecution,GetDurableExecutionState")`), so they answer every
/// unresolvable identifier as the parameter value it is.
const DURABLE_OPERATIONS: &[(&str, bool)] = &[
    ("GetDurableExecution", true),
    ("GetDurableExecutionHistory", true),
    ("StopDurableExecution", true),
    ("PauseDurableExecution", true),
    ("ResumeDurableExecution", true),
    ("DeleteDurableExecution", true),
    ("CheckpointDurableExecution", false),
    ("GetDurableExecutionState", false),
];

/// Drive one durable-execution operation on `arn`, carrying `token` where the operation
/// takes a `CheckpointToken`.
async fn drive_durable(
    router: &MultiServiceRouter,
    operation: &str,
    arn: &str,
    token: &str,
) -> Answer {
    let path = in_path(arn);
    match operation {
        "GetDurableExecution" => {
            json_call(router, "GET", &format!("{DURABLE_EXECUTIONS_URI}/{path}"), &Value::Null).await
        }
        "GetDurableExecutionHistory" => json_call(
            router,
            "GET",
            &format!("{DURABLE_EXECUTIONS_URI}/{path}/history"),
            &Value::Null,
        )
        .await,
        "StopDurableExecution" => json_call(
            router,
            "POST",
            &format!("{DURABLE_EXECUTIONS_URI}/{path}/stop"),
            &json!({ "ErrorType": "OperatorStop" }),
        )
        .await,
        "PauseDurableExecution" => json_call(
            router,
            "POST",
            &format!("{DURABLE_EXECUTIONS_URI}/{path}/pause"),
            &json!({}),
        )
        .await,
        "ResumeDurableExecution" => json_call(
            router,
            "POST",
            &format!("{DURABLE_EXECUTIONS_URI}/{path}/resume"),
            &json!({}),
        )
        .await,
        "DeleteDurableExecution" => json_call(
            router,
            "DELETE",
            &format!("{DURABLE_EXECUTIONS_URI}/{path}"),
            &Value::Null,
        )
        .await,
        "CheckpointDurableExecution" => json_call(
            router,
            "POST",
            &format!("{DURABLE_EXECUTIONS_URI}/{path}/checkpoint"),
            &json!({ "CheckpointToken": token, "Updates": [] }),
        )
        .await,
        "GetDurableExecutionState" => json_call(
            router,
            "GET",
            &format!(
                "{DURABLE_EXECUTIONS_URI}/{path}/state?CheckpointToken={}",
                in_query(token)
            ),
            &Value::Null,
        )
        .await,
        other => panic!("the suite drives no operation named {other}"),
    }
}

/// RULE: a `DurableExecutionArn` is read as a request first — an ARN of another Region
/// addresses no execution here and is the parameter violation it is — and the not-found that
/// follows names the resource that is really missing: the FUNCTION when the identifier's
/// function does not resolve, the EXECUTION only when it does.
#[tokio::test]
async fn a_durable_execution_identifier_is_classified_before_the_lookup() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "pre-lookup-durable";
    create_active(
        &router,
        &engine,
        function,
        json!({ "DurableConfig": { "ExecutionTimeout": 3_600 } }),
    )
    .await;
    let handle = start_execution(&engine, function, "live-execution", b"{}");
    let token = current_token(&engine, function, "live-execution")
        .expect("a running execution holds a checkpoint token");

    let other_id = {
        let prefix = handle.rsplit_once('/').map_or("", |(head, _)| head);
        format!("{prefix}/0123456789abcdef0123456789abcdef")
    };
    let rows = vec![
        // The Region field: a durable execution is a resource of the Region its ARN names,
        // so every spelling other than the one this endpoint serves addresses nothing here —
        // another real Region, a token that is no Region at all, and this Region's own name
        // in another case.
        IdentifierRow {
            case: "an ARN of another Region",
            arn: handle.replace(REGION, "us-west-2"),
            unresolvable: Unresolvable::Identifier,
        },
        IdentifierRow {
            case: "an ARN whose Region token names no Region",
            arn: handle.replace(REGION, "xx-fake-9"),
            unresolvable: Unresolvable::Identifier,
        },
        IdentifierRow {
            case: "an ARN whose Region is spelled in another case",
            arn: handle.replace(REGION, "US-EAST-1"),
            unresolvable: Unresolvable::Identifier,
        },
        IdentifierRow {
            case: "a function this emulator does not hold",
            arn: handle.replace(function, "no-such-function"),
            unresolvable: Unresolvable::Function,
        },
        IdentifierRow {
            case: "a version the function never published",
            arn: handle.replace(":$LATEST/", ":7/"),
            unresolvable: Unresolvable::Function,
        },
        IdentifierRow {
            case: "an execution name nothing started",
            arn: handle.replace("/live-execution/", "/no-such-execution/"),
            unresolvable: Unresolvable::Execution,
        },
        IdentifierRow {
            case: "the right execution under an id this emulator never minted",
            arn: other_id,
            unresolvable: Unresolvable::Execution,
        },
    ];

    for row in &rows {
        assert_ne!(
            row.arn, handle,
            "case {:?}: the row must name something other than the live execution",
            row.case
        );
        for (operation, models_not_found) in DURABLE_OPERATIONS {
            let case = format!("{operation} on {}", row.case);
            let answer = drive_durable(&router, operation, &row.arn, &token).await;
            let (expected_status, expected_code, expected_message) = match row.unresolvable {
                Unresolvable::Identifier => (
                    400,
                    INVALID_PARAMETER,
                    format!("Invalid durable execution arn: '{}'", row.arn),
                ),
                Unresolvable::Function if *models_not_found => {
                    (404, RESOURCE_NOT_FOUND, FUNCTION_NOT_FOUND.to_string())
                }
                Unresolvable::Function => {
                    (400, INVALID_PARAMETER, FUNCTION_NOT_FOUND.to_string())
                }
                Unresolvable::Execution => (
                    if *models_not_found { 404 } else { 400 },
                    if *models_not_found {
                        RESOURCE_NOT_FOUND
                    } else {
                        INVALID_PARAMETER
                    },
                    format!("Durable execution not found: {}", row.arn),
                ),
            };
            assert_eq!(
                answer.status,
                expected_status,
                "case {case:?}: expected {expected_status}, got {} {}",
                answer.status,
                body_of(&answer)
            );
            assert!(
                answer.error_code().contains(expected_code),
                "case {case:?}: expected {expected_code}, got {:?}",
                answer.error_code()
            );
            let reported = message(&answer);
            assert_eq!(
                reported, expected_message,
                "case {case:?}: expected {expected_message:?}, got {reported:?}"
            );
        }
    }

    // The live execution every row was derived from is untouched by all of them: the refusals
    // above resolved nothing, so nothing moved.
    let read = drive_durable(&router, "GetDurableExecution", &handle, &token).await;
    assert_eq!(
        (read.status, read.string("Status")),
        (200, Some("RUNNING".to_string())),
        "the live execution must still be running, got {} {}",
        read.status,
        body_of(&read)
    );
}

/// RULE: a `CheckpointToken` outside the form this service mints identifies no checkpoint
/// state of any execution, so it is refused as the token it is not — before the
/// `DurableExecutionArn` beside it is resolved, and whether or not that ARN resolves.
#[tokio::test]
async fn a_checkpoint_token_outside_the_minted_form_is_refused_before_the_execution() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "pre-lookup-token";
    create_active(
        &router,
        &engine,
        function,
        json!({ "DurableConfig": { "ExecutionTimeout": 3_600 } }),
    )
    .await;
    let handle = start_execution(&engine, function, "live-execution", b"{}");
    let minted = current_token(&engine, function, "live-execution")
        .expect("a running execution holds a checkpoint token");
    // An ARN whose execution this emulator does not hold, so a row shows WHICH of the two
    // values the refusal is about.
    let unheld = handle.replace("/live-execution/", "/no-such-execution/");

    // Every row is inside the member's own shape — `@length(1, 2048)` with
    // `^[A-Za-z0-9+/]+={0,2}$` (`smithy_query(query="shape", shape="CheckpointToken")`) — so
    // the boundary admits it and what refuses it is this rule. (case, the token sent)
    let rows: Vec<(&str, String)> = vec![
        ("a single base64 character", "A".to_string()),
        (
            "base64 of fewer bytes than a minted token",
            base64::engine::general_purpose::STANDARD.encode(b"short"),
        ),
        (
            "base64 of one byte fewer than a minted token",
            base64::engine::general_purpose::STANDARD.encode([7u8; 15]),
        ),
        (
            "base64 of one byte more than a minted token",
            base64::engine::general_purpose::STANDARD.encode([7u8; 17]),
        ),
        (
            "base64 of twice a minted token's bytes",
            base64::engine::general_purpose::STANDARD.encode([7u8; 32]),
        ),
    ];

    for (case, token) in &rows {
        for operation in ["CheckpointDurableExecution", "GetDurableExecutionState"] {
            for (addressed, arn) in [
                ("the live execution", &handle),
                ("an execution nothing started", &unheld),
            ] {
                let case = format!("{operation} with {case} on {addressed}");
                let answer = drive_durable(&router, operation, arn, token).await;
                assert_eq!(
                    (answer.status, answer.error_code(), message(&answer)),
                    (
                        400,
                        INVALID_PARAMETER.to_string(),
                        INVALID_CHECKPOINT_TOKEN.to_string()
                    ),
                    "case {case:?}: expected 400 {INVALID_CHECKPOINT_TOKEN:?}, got {} {}",
                    answer.status,
                    body_of(&answer)
                );
            }
        }
    }

    // The control, which is what makes the rows above about the FORM of the token: a value of
    // that form is read as a token, so on the live handle it is judged against the one the
    // execution really holds — refused with the same sentence for being the wrong token rather
    // than for being no token — and against an ARN that resolves to no execution it is the
    // ARN's own refusal that is answered.
    let forged = base64::engine::general_purpose::STANDARD.encode([7u8; 16]);
    let not_current = drive_durable(&router, "GetDurableExecutionState", &handle, &forged).await;
    assert_eq!(
        (not_current.status, message(&not_current)),
        (400, INVALID_CHECKPOINT_TOKEN.to_string()),
        "case \"a token of the minted form that nothing minted\": expected 400 \
         {INVALID_CHECKPOINT_TOKEN:?}, got {} {}",
        not_current.status,
        body_of(&not_current)
    );
    let served = drive_durable(&router, "GetDurableExecutionState", &handle, &minted).await;
    assert_eq!(
        served.status,
        200,
        "the current token must be served, got {} {}",
        served.status,
        body_of(&served)
    );
    let refused = drive_durable(&router, "GetDurableExecutionState", &unheld, &minted).await;
    let expected = format!("Durable execution not found: {unheld}");
    assert_eq!(
        (refused.status, message(&refused)),
        (400, expected.clone()),
        "case \"a minted token on an execution nothing started\": expected {expected:?}, got \
         {} {}",
        refused.status,
        body_of(&refused)
    );
}

/// `DeleteFunction` on `reference`, with `query` appended.
async fn delete_function(router: &MultiServiceRouter, reference: &str, query: &str) -> Answer {
    json_call(
        router,
        "DELETE",
        &format!("{FUNCTIONS_URI}/{reference}{query}"),
        &Value::Null,
    )
    .await
}

/// RULE: `DeleteFunction` deletes the function or one published version of it, so a
/// qualifier in the ALIAS namespace is refused with AWS's restriction — decided on the
/// request, so a function that exists is not reported as missing and a function that does
/// not exist is refused for the alias rather than for being absent.
#[tokio::test]
async fn delete_function_refuses_an_alias_qualifier_before_any_lookup() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let held = "pre-lookup-delq";
    let absent = "pre-lookup-delq-ghost";
    create_active(&router, &engine, held, json!({})).await;
    let published = json_call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{held}/versions"),
        &json!({}),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "PublishVersion must succeed, got {} {}",
        published.status,
        body_of(&published)
    );
    let created = json_call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{held}/aliases"),
        &json!({ "Name": "live", "FunctionVersion": "1" }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateAlias must succeed, got {} {}",
        created.status,
        body_of(&created)
    );

    // Alias names spanning the namespace the model's `Alias` pattern admits
    // (`^(?!^[0-9]+$)([a-zA-Z0-9-_]+)$`, from `smithy_query(query="shape", shape="Alias")`):
    // one the function HOLDS, ones it does not, and one at the qualifier member's own
    // 128-character maximum.
    let longest = "x".repeat(128);
    let aliases = [
        "live",
        "prod_2",
        "Blue-1",
        "never-created",
        longest.as_str(),
    ];
    for alias in aliases {
        for name in [held, absent] {
            // The qualifier in each place a request can carry it: the `Qualifier`
            // parameter, and the documented `FunctionName` forms that carry one.
            let addressed: Vec<(String, String, String)> = vec![
                (
                    "the Qualifier parameter".to_string(),
                    name.to_string(),
                    format!("?Qualifier={alias}"),
                ),
                (
                    "a qualified bare name".to_string(),
                    format!("{name}:{alias}"),
                    String::new(),
                ),
                (
                    "a qualified function ARN".to_string(),
                    format!("{}:{alias}", function_arn(name)),
                    String::new(),
                ),
                (
                    "a qualified partial ARN".to_string(),
                    format!("{ACCOUNT}:function:{name}:{alias}"),
                    String::new(),
                ),
            ];
            for (form, reference, query) in addressed {
                let case = format!("{name} addressed as {form} qualified by {alias:?}");
                let answer = delete_function(&router, &reference, &query).await;
                assert_eq!(
                    (answer.status, answer.error_code(), message(&answer)),
                    (
                        400,
                        INVALID_PARAMETER.to_string(),
                        ALIAS_DELETION_UNSUPPORTED.to_string()
                    ),
                    "case {case:?}: expected 400 {ALIAS_DELETION_UNSUPPORTED:?}, got {} {}",
                    answer.status,
                    body_of(&answer)
                );
            }
        }
    }

    // Nothing was deleted: the function, its published version and the alias the rows named
    // are all still readable.
    for (case, uri) in [
        ("the function", format!("{FUNCTIONS_URI}/{held}")),
        (
            "its published version",
            format!("{FUNCTIONS_URI}/{held}?Qualifier=1"),
        ),
        ("its alias", format!("{FUNCTIONS_URI}/{held}/aliases/live")),
    ] {
        let read = json_call(&router, "GET", &uri, &Value::Null).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: a refused delete must leave it readable, got {} {}",
            read.status,
            body_of(&read)
        );
    }

    // The qualifiers that are NOT alias names keep their own answers, which is what makes the
    // rows above about the alias namespace: the unpublished version cannot be deleted on its
    // own, and a published version number is deleted.
    let latest = delete_function(&router, held, &format!("?Qualifier={LATEST}")).await;
    assert_eq!(
        (latest.status, latest.error_code(), message(&latest)),
        (
            400,
            INVALID_PARAMETER.to_string(),
            format!("{LATEST} version cannot be deleted without deleting the function.")
        ),
        "case \"the unpublished version\": expected its own refusal, got {} {}",
        latest.status,
        body_of(&latest)
    );
    // The version the alias points at is referenced, so the alias goes first.
    let unaliased = json_call(
        &router,
        "DELETE",
        &format!("{FUNCTIONS_URI}/{held}/aliases/live"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        unaliased.status,
        204,
        "DeleteAlias must succeed, got {} {}",
        unaliased.status,
        body_of(&unaliased)
    );
    let version = delete_function(&router, held, "?Qualifier=1").await;
    assert_eq!(
        version.status,
        204,
        "case \"a published version number\": expected the delete to be served, got {} {}",
        version.status,
        body_of(&version)
    );
}

/// `CreateAlias` on `reference`, carrying `body`.
async fn create_alias(router: &MultiServiceRouter, reference: &str, body: &Value) -> Answer {
    json_call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{reference}/aliases"),
        body,
    )
    .await
}

/// RULE: an alias write resolves the function at the version its request named, so its
/// not-found names the function's own ARN carrying exactly that version — the unpublished
/// version's label included, which this refusal states rather than collapsing.
#[tokio::test]
async fn an_alias_write_names_the_function_at_the_version_it_resolved() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let absent = "pre-lookup-alias-ghost";

    // Versions spanning what `VersionWithLatestPublished` admits (`^(\$LATEST(\.PUBLISHED)?
    // |[0-9]+)$`, from `smithy_query(query="shape", shape="VersionWithLatestPublished")`):
    // the unpublished label and published numbers at and far past the first one.
    for version in [LATEST, "1", "7", "4096"] {
        for (form, reference) in [
            ("the bare name", absent.to_string()),
            ("the function ARN", function_arn(absent)),
            ("the partial ARN", format!("{ACCOUNT}:function:{absent}")),
        ] {
            let case = format!("FunctionVersion {version:?} addressed by {form}");
            let answer = create_alias(
                &router,
                &reference,
                &json!({ "Name": "live", "FunctionVersion": version }),
            )
            .await;
            let expected = format!("Function not found: {}:{version}", function_arn(absent));
            assert_eq!(
                (answer.status, answer.error_code(), message(&answer)),
                (404, RESOURCE_NOT_FOUND.to_string(), expected.clone()),
                "case {case:?}: expected 404 {expected:?}, got {} {}",
                answer.status,
                body_of(&answer)
            );
        }
    }

    // The control: on a function this emulator holds, the same write is served and the alias
    // reads back — so the rows above are the resolution failing rather than the operation
    // refusing everything.
    let held = "pre-lookup-alias";
    create_active(&router, &engine, held, json!({})).await;
    let created = create_alias(
        &router,
        held,
        &json!({ "Name": "live", "FunctionVersion": LATEST }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateAlias on a held function must be served, got {} {}",
        created.status,
        body_of(&created)
    );
    let read = json_call(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/{held}/aliases/live"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        (read.status, read.string("FunctionVersion")),
        (200, Some(LATEST.to_string())),
        "GetAlias must report the alias the create stored, got {} {}",
        read.status,
        body_of(&read)
    );
}

/// RULE: `CreateAlias` resolves the function itself, so a `FunctionName` carrying any other
/// qualifier is refused with AWS's fixed sentence for a derived qualifier that does not match
/// the specified one — before any lookup, so the answer is the same whether or not the
/// function exists.
#[tokio::test]
async fn an_alias_create_refuses_a_name_whose_qualifier_disagrees() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let held = "pre-lookup-derived";
    let absent = "pre-lookup-derived-ghost";
    create_active(&router, &engine, held, json!({})).await;

    // Every kind of qualifier the member's pattern admits past the unpublished version: a
    // published number and an alias name (`NamespacedFunctionName`'s own pattern admits
    // `(:(\$LATEST|[a-zA-Z0-9-_]+))?` after the name, so the boundary already refuses
    // `$LATEST.PUBLISHED` in this member).
    for qualifier in ["1", "live", "2048", "Blue_1"] {
        for name in [held, absent] {
            for (form, reference) in [
                ("a qualified bare name".to_string(), format!("{name}:{qualifier}")),
                (
                    "a qualified function ARN".to_string(),
                    format!("{}:{qualifier}", function_arn(name)),
                ),
                (
                    "a qualified partial ARN".to_string(),
                    format!("{ACCOUNT}:function:{name}:{qualifier}"),
                ),
            ] {
                let case = format!("{name} as {form} qualified by {qualifier:?}");
                let answer = create_alias(
                    &router,
                    &reference,
                    &json!({ "Name": "blue", "FunctionVersion": LATEST }),
                )
                .await;
                assert_eq!(
                    (answer.status, answer.error_code(), message(&answer)),
                    (
                        400,
                        INVALID_PARAMETER.to_string(),
                        DERIVED_QUALIFIER_MISMATCH.to_string()
                    ),
                    "case {case:?}: expected 400 {DERIVED_QUALIFIER_MISMATCH:?}, got {} {}",
                    answer.status,
                    body_of(&answer)
                );
            }
        }
    }

    // The one qualifier that AGREES with what this operation resolves is served: the
    // unpublished version the unqualified name already addresses.
    let served = create_alias(
        &router,
        &format!("{held}:{LATEST}"),
        &json!({ "Name": "blue", "FunctionVersion": LATEST }),
    )
    .await;
    assert_eq!(
        served.status,
        201,
        "case \"a name qualified by the unpublished version\": expected the create to be \
         served, got {} {}",
        served.status,
        body_of(&served)
    );
    // Nothing the refused rows asked for was stored: the function holds exactly the alias the
    // served create wrote.
    let listed = json_call(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/{held}/aliases"),
        &Value::Null,
    )
    .await;
    let names: Vec<String> = listed
        .json()
        .get("Aliases")
        .and_then(Value::as_array)
        .map(|aliases| {
            aliases
                .iter()
                .filter_map(|alias| alias.get("Name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        names,
        vec!["blue".to_string()],
        "the refused creates must have stored nothing, got {}",
        body_of(&listed)
    );
}

/// Call one tag operation on `resource`.
async fn call_tag_operation(
    router: &MultiServiceRouter,
    operation: &str,
    resource: &str,
) -> Answer {
    match operation {
        "ListTags" => json_call(router, "GET", &format!("{TAGS_URI}/{resource}"), &Value::Null).await,
        "TagResource" => json_call(
            router,
            "POST",
            &format!("{TAGS_URI}/{resource}"),
            &json!({ "Tags": { "team": "orders" } }),
        )
        .await,
        "UntagResource" => send(
            router,
            "DELETE",
            &format!("{TAGS_URI}/{resource}?tagKeys=team"),
            "application/json",
            Vec::new(),
            &[],
        )
        .await,
        other => panic!("the suite drives no operation named {other}"),
    }
}

/// RULE: the tag operations address a resource by its ARN, so the not-found names the
/// resource KIND that ARN pointed at wherever AWS words one for it — an event source mapping
/// by its ARN — while a kind AWS answers with its canonical sentence keeps that sentence.
#[tokio::test]
async fn a_tag_operation_names_the_event_source_mapping_it_could_not_find() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let absent_function = "pre-lookup-tags-ghost";

    // The mapping ids are UUIDs the `Resource` pattern admits in either hex case
    // (`event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-…`, from
    // `smithy_query(query="operation", operation="ListTags")`); this account holds no mapping
    // under any of them.
    let mappings = [
        "f95f3737-6462-4bd6-a163-594d39fa3e17",
        "00000000-0000-4000-8000-000000000000",
        "A0F06582-4663-4865-BD7A-88EBCD05A206",
    ];
    for uuid in mappings {
        let resource = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:event-source-mapping:{uuid}");
        for operation in ["ListTags", "TagResource", "UntagResource"] {
            let case = format!("{operation} on the mapping {uuid}");
            let answer = call_tag_operation(&router, operation, &resource).await;
            let expected = format!("Event source mapping not found: {resource}");
            assert_eq!(
                (answer.status, answer.error_code(), message(&answer)),
                (404, RESOURCE_NOT_FOUND.to_string(), expected.clone()),
                "case {case:?}: expected 404 {expected:?}, got {} {}",
                answer.status,
                body_of(&answer)
            );
        }
    }

    // The other resource kinds the same member admits keep their own answers, which is what
    // makes the rows above the mapping's own sentence: a FUNCTION is named by the function
    // sentence, and a code signing configuration by Lambda's canonical one.
    for (case, resource, expected) in [
        (
            "a function ARN nothing holds",
            function_arn(absent_function),
            format!("Function not found: {}", function_arn(absent_function)),
        ),
        (
            "a code signing configuration ARN nothing holds",
            format!(
                "arn:aws:lambda:{REGION}:{ACCOUNT}:code-signing-config:csc-0123456789abcdefg"
            ),
            CANONICAL_NOT_FOUND.to_string(),
        ),
    ] {
        let answer = call_tag_operation(&router, "ListTags", &resource).await;
        assert_eq!(
            (answer.status, message(&answer)),
            (404, expected.clone()),
            "case {case:?}: expected 404 {expected:?}, got {} {}",
            answer.status,
            body_of(&answer)
        );
    }
}
