// SPDX-License-Identifier: CC0-1.0

//! How the MODULE part of a python `Handler` is resolved to a file of the deployment
//! package.
//!
//! RULE: the python runtime resolves the module part of the handler string as a path
//! relative to the task root the deployment package is extracted at, so the same module file
//! is named by its dotted path and by the directory-separated path to it, and a directory on
//! the way to it is a package whether or not an `__init__.py` was shipped in it — the import
//! system makes a package out of a directory that holds no `__init__.py`. The module that
//! imports is the file at the resolved path: `__file__` inside the handler is that path under
//! the task root, and `Invoke` answers the handler's value with no `X-Amz-Function-Error`.
//! The `Handler` member itself is stored and read back verbatim
//! (`CreateFunctionRequest$Handler` / `UpdateFunctionConfigurationRequest$Handler` ->
//! `Handler`, `@length min 0 max 128`, `@pattern ^[^\s]+$`, which constrain the string and
//! nothing about how it resolves).
//!
//! The rows span what the rule generalises over: the FORM of the module part (dotted, and
//! directory-separated), how DEEP the module sits in the package (beside the handler's
//! siblings, one directory down, three directories down), and whether the directories on the
//! way to it hold an `__init__.py` (a shipped package, and directories that ship none). Every
//! row runs the same handler body out of a different module, so what differs between the rows
//! is only which file the handler string resolved to.
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call, router_on};
// The one .zip writer this crate's suites package a handler with, exported by the suite that
// first needed it rather than written again here.
use crate::node_invoke_run::package;

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. Nothing here
/// is about authorization: the handler makes no call of its own.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// Where a python managed runtime extracts the deployment package, which is the directory
/// every module of it reports itself at.
const TASK_ROOT: &str = "/var/task";

/// The token the invocation carries, which the handler answers REVERSED: the payload is then
/// computed by the module that ran rather than echoed back.
const TOKEN: &str = "handler-path-token";

/// Lambda on its own engine, reached the way the production router reaches it: this suite's
/// handler calls no other service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    router_on(&engine)
}

/// The module body every row's handler is, reporting which module it is, the file it was
/// loaded from and the token it reversed.
fn module_source(via: &str) -> String {
    format!(
        "VIA = {via:?}\n\
         \n\
         \n\
         def handler(event, context):\n\
         \x20   return {{\"via\": VIA, \"file\": __file__, \"token\": event[\"token\"][::-1]}}\n"
    )
}

/// The entries every row's package holds: the same handler body in four places — inside a
/// directory that ships an `__init__.py`, inside one that ships none, and three directories
/// down with none of them shipping one.
fn entries() -> Vec<(String, String)> {
    vec![
        ("pkg/__init__.py".to_string(), String::new()),
        ("pkg/app.py".to_string(), module_source("pkg")),
        ("plain/mod.py".to_string(), module_source("plain")),
        (
            "deep/er/still/mod.py".to_string(),
            module_source("deep"),
        ),
    ]
}

/// One row: the `Handler` the function is configured with, which module must answer, and the
/// file that module must report.
struct Row {
    /// The case name, stated in every assertion.
    case: &'static str,
    /// The function the row is deployed as.
    function: &'static str,
    /// The `Handler` the row submits, stored and read back verbatim.
    handler: &'static str,
    /// The `VIA` of the module that must have answered.
    via: &'static str,
    /// The path under the task root the answering module must report as `__file__`.
    file: &'static str,
}

/// The rows, spanning the forms a handler's module part is written in and the depth it
/// resolves through.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a dotted path into a directory that ships an __init__.py",
            function: "handler-path-dotted-package",
            handler: "pkg.app.handler",
            via: "pkg",
            file: "pkg/app.py",
        },
        Row {
            case: "the slash path to that same module",
            function: "handler-path-slash-package",
            handler: "pkg/app.handler",
            via: "pkg",
            file: "pkg/app.py",
        },
        Row {
            case: "a slash path one directory down that ships no __init__.py",
            function: "handler-path-slash-plain",
            handler: "plain/mod.handler",
            via: "plain",
            file: "plain/mod.py",
        },
        Row {
            case: "a slash path three directories down, none shipping an __init__.py",
            function: "handler-path-slash-deep",
            handler: "deep/er/still/mod.handler",
            via: "deep",
            file: "deep/er/still/mod.py",
        },
        Row {
            case: "the dotted path to that same module",
            function: "handler-path-dotted-deep",
            handler: "deep.er.still.mod.handler",
            via: "deep",
            file: "deep/er/still/mod.py",
        },
    ]
}

/// RULE: the module part of a `Handler` resolves to the file at that path under the task
/// root, in its dotted form and in its directory-separated form alike and through
/// directories that ship no `__init__.py`, so the invocation answers that module's value.
#[tokio::test]
async fn a_handlers_module_part_resolves_to_the_file_at_its_path() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let router = emulator();

    let held = entries();
    let packaged: Vec<(&str, &str)> = held
        .iter()
        .map(|(name, source)| (name.as_str(), source.as_str()))
        .collect();
    let archive = package(&packaged);
    let reversed: String = TOKEN.chars().rev().collect();

    for row in rows() {
        let case = row.case;
        let created = call(
            &router,
            "POST",
            FUNCTIONS_URI,
            &json!({
                "FunctionName": row.function,
                "Role": ROLE,
                "Runtime": "python3.12",
                "Handler": row.handler,
                "Timeout": 25,
                "Code": {
                    "ZipFile": base64::engine::general_purpose::STANDARD.encode(&archive),
                },
            }),
        )
        .await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: expected CreateFunction to answer 201, got {} {}",
            created.status,
            created.text()
        );
        // The member is stored as submitted: the resolution is the runtime's, and nothing of
        // it is written back into the configuration.
        let stored = created.string("Handler");
        assert_eq!(
            stored.as_deref(),
            Some(row.handler),
            "case {case:?}: expected the stored Handler {:?}, got {stored:?}",
            row.handler
        );
        await_function_active(&router, case, row.function).await;

        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{}/invocations", row.function),
            &json!({ "token": TOKEN }),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
            answered.status,
            answered.text()
        );
        // The import fault this rule is about is reported exactly here: a 200 carrying the
        // runtime's own fault document instead of the handler's value.
        assert_eq!(
            answered.header("x-amz-function-error"),
            None,
            "case {case:?}: the handler's module must import and run, got {}",
            answered.text()
        );
        let payload = answered.json();
        let expected = json!({
            "via": row.via,
            "file": format!("{TASK_ROOT}/{}", row.file),
            "token": reversed,
        });
        assert_eq!(
            payload, expected,
            "case {case:?}: expected the payload {expected}, got {payload}"
        );
    }
}
