// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHERE an initialization failure of a `python3.x` function happened,
//! and for a handler organised into a PACKAGE, driven over real HTTP through the router.
//!
//! Two rules are under test, each over a table of inputs:
//!
//! * a failure raised while the execution environment was still being INITIALIZED is reported
//!   with the frames that locate it — a module whose own top-level code raised carries the
//!   stack that raise stood on, ending in the module's own body, and a module that does not
//!   compile carries the one frame a syntax reporter has: the file, the line and that line's
//!   own source text. Neither reports a frame of the emulator's own runtime;
//! * a `Handler` naming a module INSIDE a package names the same module whether it is
//!   written with directory separators or with dots, so the module is imported as a submodule
//!   of its packages: a relative import inside it resolves, and a data file beside it loads
//!   through its own `__file__`.
//!
//! The rows differ along what each rule generalises over: which class of failure the package
//! produces and where in the module it stands, and how deep the handler's package is, how its
//! module path is spelled and which kind of import the module makes.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ACTIVATION_DELAY;
use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::invoke_request_id::is_host_bound;
// The one multi-entry deployment-archive writer this target has.
use crate::node_invoke_run::package;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A SigV4 credential scope naming this service's signing name (`lambda`) in `us-east-1`.
/// Nothing in it is verified: the harness turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/lambda/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` every row of this suite runs.
const PYTHON: &str = "python3.12";

/// The directory a function's own deployment package is mounted at, which is what a frame of
/// one of its modules names.
const TASK_ROOT: &str = "/var/task";

/// The header AWS reports an invocation whose function failed in.
const FUNCTION_ERROR_HEADER: &str = "x-amz-function-error";

/// How long past a due instant this suite waits before calling. Every transition is owed by
/// the CLOCK, so nothing here sleeps on the emulator's behalf.
const SLACK: Duration = Duration::from_millis(150);

/// How many times a call waits out one of the emulator's own host bounds before its answer is
/// read as the run's.
const SLOT_ATTEMPTS: usize = 6;

/// What a dispatched request answered.
struct Answer {
    status: u16,
    headers: http::HeaderMap,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }

    /// The member `name` of the answered document, as text.
    fn member(&self, name: &str) -> Option<String> {
        self.json()
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The frames the answered error document carries.
    fn frames(&self) -> Vec<String> {
        self.json()
            .get("stackTrace")
            .and_then(Value::as_array)
            .map(|frames| {
                frames
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// One service mounted on its own engine, reached the way the production router reaches it.
fn router_on(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Dispatch one request.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &[u8]) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.us-east-1.amazonaws.com{uri}"))
        .header("host", "lambda.us-east-1.amazonaws.com")
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// Create a function holding `entries` and configured with `handler`, and wait out the
/// provisioning window the create documents.
async fn create_function(
    router: &MultiServiceRouter,
    name: &str,
    entries: &[(&str, &str)],
    handler: &str,
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": PYTHON,
            "Handler": handler,
            "Timeout": 10,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(entries)),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "CreateFunction {name:?} must succeed, got {} {}",
        created.status,
        created.text()
    );
    tokio::time::sleep(ACTIVATION_DELAY + SLACK).await;
}

/// `Invoke` the function `name`, re-driven while the answer reports one of the emulator's own
/// HOST BOUNDS rather than what the run came to.
async fn invoke(router: &MultiServiceRouter, name: &str) -> Answer {
    let uri = format!("{FUNCTIONS_URI}/{name}/invocations");
    let mut answered = call(router, "POST", &uri, b"{}").await;
    for _ in 1..SLOT_ATTEMPTS {
        if !is_host_bound(answered.status, &answered.text()) {
            break;
        }
        tokio::time::sleep(SLACK).await;
        answered = call(router, "POST", &uri, b"{}").await;
    }
    answered
}

/// RULE: a failure raised while the environment was still being initialized is reported with
/// the frames that LOCATE it — the stack a module-level raise stood on, and the compiler's own
/// one frame for a module that does not compile.
///
/// The rows span what the rule generalises over: which class of failure the package produces
/// (an exception its own top-level code raised, and one the compiler refused the module for),
/// which line of the module it stands on, and whether the module is at the archive's root or
/// inside a package.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_initialization_failure_names_where_in_the_package_it_happened() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    /// What the frames of one row must say.
    enum Frames {
        /// The stack of a raise: the class it was raised under, and the LAST frame, which is
        /// the module's own body — its file, its line and its source text.
        Raised(&'static str, String),
        /// The one frame a syntax reporter has, which is the whole stack.
        Compiler(&'static str, String),
    }

    /// One row: the package it creates, the handler it configures, and what the frames of the
    /// failure must say.
    struct Case<'a> {
        case: &'static str,
        entries: Vec<(&'a str, &'a str)>,
        handler: &'static str,
        frames: Frames,
    }

    let module_level = "import collections\n\nraise LookupError('no such table')\n";
    let nested_module_level = "VALUES = {}\n\n\ndef load():\n    return VALUES['absent']\n\n\nload()\n";
    let unclosed = "def handler(event, context):\n    return {'ok': True\n";
    let unclosed_later = "VALUE = 1\n\n\ndef handler(event, context):\n    return [VALUE\n";

    let cases: Vec<Case<'_>> = vec![
        Case {
            case: "a module-level raise",
            entries: vec![("index.py", module_level)],
            handler: "index.handler",
            frames: Frames::Raised(
                "LookupError",
                format!(
                    "  File \"{TASK_ROOT}/index.py\", line 3, in <module>\n    raise \
                     LookupError('no such table')\n"
                ),
            ),
        },
        Case {
            case: "a module-level call that raised deeper in the module",
            entries: vec![("index.py", nested_module_level)],
            handler: "index.handler",
            frames: Frames::Raised(
                "KeyError",
                format!(
                    "  File \"{TASK_ROOT}/index.py\", line 5, in load\n    return \
                     VALUES['absent']\n"
                ),
            ),
        },
        Case {
            case: "a module-level raise inside a package",
            entries: vec![("pkg/__init__.py", ""), ("pkg/mod.py", module_level)],
            handler: "pkg/mod.handler",
            frames: Frames::Raised(
                "LookupError",
                format!(
                    "  File \"{TASK_ROOT}/pkg/mod.py\", line 3, in <module>\n    raise \
                     LookupError('no such table')\n"
                ),
            ),
        },
        Case {
            case: "a module that does not compile",
            entries: vec![("index.py", unclosed)],
            handler: "index.handler",
            frames: Frames::Compiler(
                "Runtime.UserCodeSyntaxError",
                format!("  File \"{TASK_ROOT}/index.py\" Line 2\n        return {{'ok': True\n"),
            ),
        },
        Case {
            case: "a module that does not compile further down",
            entries: vec![("index.py", unclosed_later)],
            handler: "index.handler",
            frames: Frames::Compiler(
                "Runtime.UserCodeSyntaxError",
                format!("  File \"{TASK_ROOT}/index.py\" Line 5\n        return [VALUE\n"),
            ),
        },
    ];

    for (index, row) in cases.iter().enumerate() {
        let case = row.case;
        let name = format!("init-frames-{index}");
        create_function(&router, &name, &row.entries, row.handler).await;
        let answered = invoke(&router, &name).await;
        assert_eq!(
            (
                answered.status,
                answered.header(FUNCTION_ERROR_HEADER).as_deref()
            ),
            (200, Some("Unhandled")),
            "case {case:?}: expected the runtime's own failure, got {} {}",
            answered.status,
            answered.text()
        );
        let reported = answered.frames();
        match &row.frames {
            Frames::Raised(class, last) => {
                assert_eq!(
                    answered.member("errorType").as_deref(),
                    Some(*class),
                    "case {case:?}: expected the class {class}, got {}",
                    answered.text()
                );
                assert_eq!(
                    reported.last().map(String::as_str),
                    Some(last.as_str()),
                    "case {case:?}: expected the raising frame {last:?}, got {reported:?}"
                );
            }
            Frames::Compiler(class, only) => {
                assert_eq!(
                    answered.member("errorType").as_deref(),
                    Some(*class),
                    "case {case:?}: expected the class {class}, got {}",
                    answered.text()
                );
                assert_eq!(
                    reported,
                    vec![only.clone()],
                    "case {case:?}: expected the one compiler frame {only:?}, got {reported:?}"
                );
            }
        }
        // No frame of the emulator's own runtime is part of a reported stack: every frame
        // names a file of the package or a module of the language itself.
        for frame in &reported {
            assert!(
                !frame.contains("lambda-runtime"),
                "case {case:?}: expected no frame of the emulator's own runtime, got {frame:?}"
            );
        }
    }
}

/// RULE: a `Handler` naming a module inside a package imports that module as a SUBMODULE of
/// its packages, so a relative import inside it resolves and a file beside it loads through
/// its own `__file__`.
///
/// The rows span what the rule generalises over: how the module path is spelled (with
/// directory separators and with dots), how deep the package is (one level and two), and what
/// the module reaches through its package (a relative import of a sibling, a relative import
/// from the package above it, an absolute import of the package, and a data file beside it).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_handler_inside_a_package_imports_as_a_submodule_of_it() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // The handler reports what its package gave it: the module's own name and package, the
    // value a relative import answered, and the text of the data file beside it.
    let nested = "from . import helper\nfrom .. import NAME\nimport os\n\n\n\
         def handler(event, context):\n    \
             here = os.path.dirname(os.path.abspath(__file__))\n    \
             with open(os.path.join(here, 'data.txt')) as stream:\n        \
                 held = stream.read()\n    \
             return {\n        \
                 'module': __name__,\n        \
                 'package': __package__,\n        \
                 'sibling': helper.VALUE,\n        \
                 'above': NAME,\n        \
                 'data': held,\n    \
             }\n";
    let flat = "import pkg\nfrom . import helper\n\n\n\
         def handler(event, context):\n    \
             return {\n        \
                 'module': __name__,\n        \
                 'package': __package__,\n        \
                 'sibling': helper.VALUE,\n        \
                 'above': pkg.NAME,\n        \
                 'data': 'none',\n    \
             }\n";

    let nested_entries: &[(&str, &str)] = &[
        ("pkg/__init__.py", "NAME = 'pkg'\n"),
        ("pkg/sub/__init__.py", ""),
        ("pkg/sub/helper.py", "VALUE = 'helped'\n"),
        ("pkg/sub/mod.py", nested),
        ("pkg/sub/data.txt", "beside the module\n"),
    ];
    let flat_entries: &[(&str, &str)] = &[
        ("pkg/__init__.py", "NAME = 'pkg'\n"),
        ("pkg/helper.py", "VALUE = 'helped'\n"),
        ("pkg/mod.py", flat),
    ];

    /// One row: the package it creates, the handler string naming the module inside it, and
    /// the readings that module must report.
    struct Case<'a> {
        case: &'static str,
        entries: &'a [(&'a str, &'a str)],
        handler: &'static str,
        expected: Value,
    }

    let cases: Vec<Case<'_>> = vec![
        Case {
            case: "a module two packages deep, named with separators",
            entries: nested_entries,
            handler: "pkg/sub/mod.handler",
            expected: json!({
                "module": "pkg.sub.mod",
                "package": "pkg.sub",
                "sibling": "helped",
                "above": "pkg",
                "data": "beside the module\n",
            }),
        },
        Case {
            case: "the same module named with dots",
            entries: nested_entries,
            handler: "pkg.sub.mod.handler",
            expected: json!({
                "module": "pkg.sub.mod",
                "package": "pkg.sub",
                "sibling": "helped",
                "above": "pkg",
                "data": "beside the module\n",
            }),
        },
        Case {
            case: "a module one package deep, named with separators",
            entries: flat_entries,
            handler: "pkg/mod.handler",
            expected: json!({
                "module": "pkg.mod",
                "package": "pkg",
                "sibling": "helped",
                "above": "pkg",
                "data": "none",
            }),
        },
    ];

    for (index, row) in cases.iter().enumerate() {
        let case = row.case;
        let expected = &row.expected;
        let name = format!("package-handler-{index}");
        create_function(&router, &name, row.entries, row.handler).await;
        let answered = invoke(&router, &name).await;
        assert_eq!(
            (
                answered.status,
                answered.header(FUNCTION_ERROR_HEADER).as_deref()
            ),
            (200, None),
            "case {case:?}: expected a clean 200, got {} {}",
            answered.status,
            answered.text()
        );
        assert_eq!(
            answered.json(),
            *expected,
            "case {case:?}: expected the package's own readings {expected}, got {}",
            answered.text()
        );
    }
}
