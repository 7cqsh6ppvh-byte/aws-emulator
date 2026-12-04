// SPDX-License-Identifier: CC0-1.0

//! What a handler reaches of the STANDARD LIBRARY once it has imported the AWS SDK a managed
//! `python3.x` runtime supplies, driven end to end over `Invoke`.
//!
//! RULE: a submodule that is imported is bound as an attribute of its own package — "when a
//! submodule is loaded using any mechanism, a binding is placed in the parent package's
//! namespace to the submodule object" (the Python language reference, *The import system*) —
//! and the AWS SDK this runtime supplies imports the standard library's URL module when it is
//! imported, because the SDK is built on it: the header value a copy carries is a
//! percent-encoded object key. So a handler that has imported the SDK reaches `urllib.parse`
//! through a plain `import urllib`, having imported that submodule nowhere itself, and what it
//! reaches IS the module the import system put in `sys.modules`.
//!
//! The rows differ along what the rule generalises over: WHICH form brings the SDK in (the
//! package, a name out of it, a submodule of it), WHERE each import stands (both at module
//! scope, the package import inside the handler, the SDK import inside the handler), WHICH
//! function of the URL module the handler then calls (`unquote_plus`, `quote`, `urlencode`,
//! `urlsplit`, `unquote`), and HOW the module is reached (as an attribute of its package, as a
//! name imported out of it, and as the entry `sys.modules` holds).
//!
//! Every row RUNS a handler, so the suite takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]), and each row's handler
//! imports the URL module nowhere itself: a row that answers its value can only have reached it
//! through the binding the SDK's own import left behind.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call, router_on};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound, and the prefix every function request below is built on.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The module and attribute every package below carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. No handler here
/// calls another service, so nothing is signed as it.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `python3.x` release every row runs under: the one the recorded handler of this rule was
/// deployed with. The rule is the import system's and holds for every release; what the rows
/// below span is the import FORMS, so the release is held still.
const RUNTIME: &str = "python3.12";

/// The `Timeout` every function this suite creates carries, in seconds.
///
/// It bounds the WALL CLOCK one run may spend (`state::execution::run_budget`), and these
/// handlers only import and return, so what it has to cover is the host's own scheduling: this
/// target runs its suites in parallel over `state::execution::max_concurrent_runs` run slots, so
/// a run can sit mid-flight while other suites hold the CPU. Generous for that reason — nothing
/// here tests a function's own timeout.
const FUNCTION_TIMEOUT_SECONDS: i32 = 25;

/// One row: the source a handler is deployed with, and the value it must answer.
struct Row {
    case: &'static str,
    /// The module-scope lines of the handler's module.
    module: &'static str,
    /// One statement run inside the handler before it answers, or `""` for none.
    inside: &'static str,
    /// The expression the handler answers under `reached`, which may only use what the row
    /// imported.
    expression: &'static str,
    /// What that expression must evaluate to.
    reached: Value,
}

/// The function the row at `index` deploys, so one row's function is its own.
fn function_name(index: usize) -> String {
    format!("sdk-url-module-row-{index}")
}

impl Row {
    /// The module this row deploys: its own lines, then a handler that answers the expression.
    fn source(&self) -> String {
        let inside = if self.inside.is_empty() {
            String::new()
        } else {
            format!("    {}\n", self.inside)
        };
        format!(
            "{module}\n\n\ndef lambda_handler(event, context):\n{inside}    return \
             {{\"reached\": {expression}}}\n",
            module = self.module,
            expression = self.expression,
        )
    }
}

/// The rows.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the SDK's package imported beside a plain urllib",
            module: "import boto3\nimport urllib",
            inside: "",
            expression: r#"urllib.parse.unquote_plus("uploads/a+b%2Fc.txt")"#,
            reached: json!("uploads/a b/c.txt"),
        },
        Row {
            case: "a name imported out of the SDK's package",
            module: "from boto3 import client\nimport urllib",
            inside: "",
            expression: r#"urllib.parse.quote("a b/c")"#,
            reached: json!("a%20b/c"),
        },
        Row {
            case: "a submodule of the SDK imported",
            module: "import boto3.session\nimport urllib",
            inside: "",
            expression: r#"urllib.parse.urlencode({"k": "v w"})"#,
            reached: json!("k=v+w"),
        },
        Row {
            case: "the package imported inside the handler",
            module: "import boto3",
            inside: "import urllib",
            expression: r#"urllib.parse.urlsplit("https://host/path?q=1").query"#,
            reached: json!("q=1"),
        },
        Row {
            case: "the SDK imported inside the handler",
            module: "import urllib",
            inside: "import boto3",
            expression: r#"urllib.parse.quote("a b")"#,
            reached: json!("a%20b"),
        },
        Row {
            case: "the module reached as a name imported out of its package",
            module: "import boto3\nfrom urllib import parse",
            inside: "",
            expression: r#"parse.unquote("a%20b")"#,
            reached: json!("a b"),
        },
        Row {
            case: "the entry sys.modules holds",
            module: "import boto3\nimport sys",
            inside: "",
            expression: r#""urllib.parse" in sys.modules"#,
            reached: json!(true),
        },
        Row {
            case: "the attribute IS the module the import system placed",
            module: "import boto3\nimport sys\nimport urllib",
            inside: "",
            expression: r#"urllib.parse is sys.modules["urllib.parse"]"#,
            reached: json!(true),
        },
    ]
}

/// Create the function `name`, running `source` under [`RUNTIME`].
async fn given_function(router: &MultiServiceRouter, case: &str, name: &str, source: &str) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT_SECONDS,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction {name:?} to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// RULE: the standard-library module the supplied SDK is built on is bound on its own package
/// for every handler that has imported that SDK, whichever form either import takes.
#[tokio::test]
async fn an_sdk_import_binds_the_url_module_on_its_own_package() {
    let _stream = one_invocation_stream_at_a_time().await;
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let name = function_name(index);
        given_function(&router, case, &name, &row.source()).await;

        let answered = call(
            &router,
            "POST",
            &format!("{FUNCTIONS_URI}/{name}/invocations"),
            &json!({}),
        )
        .await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
            answered.status,
            answered.text()
        );
        let payload = answered.json();
        assert_eq!(
            answered.header("x-amz-function-error"),
            None,
            "case {case:?}: expected the handler's own answer, got a function error with \
             {payload}"
        );
        assert_eq!(
            payload.get("reached"),
            Some(&row.reached),
            "case {case:?}: expected {} from {:?}, got {payload}",
            row.reached,
            row.expression
        );
    }
}
