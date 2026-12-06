// SPDX-License-Identifier: CC0-1.0

//! What a running function reads out of the two bodies of TEXT this crate carries into the
//! binary: the standard library its interpreter ships, and the Smithy model of each service a
//! call may be made to.
//!
//! RULE under test: **a body of text this crate embeds for a reader that only sometimes reads
//! it is carried COMPRESSED and expanded on the first read, so what a reader gets back is the
//! whole document the build compressed — byte for byte, slice for slice — and nothing about
//! what it reads depends on how the text was carried in.** Both bodies are read through that
//! one mechanism: the library a traceback frame's module is written in is one stream the whole
//! table indexes into, and each service's model is a stream of its own, expanded at most once
//! per process on the first call bound by it.
//!
//! What the rows generalise over is WHICH document and HOW IT SITS in the text:
//!
//! * for the library — a module at the top of it, a module inside a package, a package's own
//!   module, and the largest module the library holds, each read by the name a frame would
//!   state for it, plus a name the library holds no module under;
//! * for the models — the LARGEST model this crate embeds (Amazon EC2's) down to one of the
//!   smallest (AWS STS's), across four protocols, each probed with an operation its own model
//!   declares and with a name no model declares.
//!
//! Nothing here asserts a length or a digest written out by hand. A module's text is required
//! to COMPILE as the Python it is and to carry what only that module's source carries, and to
//! carry nothing of its neighbour's — which a stream expanded short, or sliced at the wrong
//! offsets, cannot satisfy. A model's text is required to bind the operations that model
//! declares and no others, which is the SDK reading the model itself.
//!
//! Both suites RUN a handler, so each takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call, router_on};
use crate::node_invoke_run::package;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// Lambda alone: no row here needs the called service mounted, because what is asserted is
/// what the SDK and the interpreter read out of this crate's own embedded text.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    router_on(&engine)
}

/// Create the function `name` out of `source` and wait for it to be invocable.
async fn deploy(router: &MultiServiceRouter, case: &str, name: &str, source: &str) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "lambda_function.lambda_handler",
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&[("lambda_function.py", source)])),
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
    await_function_active(router, case, name).await;
}

/// Invoke `name` with `event` and answer the document the handler returned.
async fn invoked(router: &MultiServiceRouter, case: &str, name: &str, event: &Value) -> Value {
    let answered = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        event,
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
        answered.status,
        answered.text()
    );
    // A handler that returns is a successful invocation: the in-band signal is set only where
    // the handler's own code raised.
    assert_eq!(
        answered.header("x-amz-function-error"),
        None,
        "case {case:?}: expected no X-Amz-Function-Error from a handler that returned, got {}",
        answered.text()
    );
    answered.json()
}

/// One library row: the name a frame of that module states, and a fragment only that module's
/// own source carries.
struct ModuleRow {
    case: &'static str,
    named: &'static str,
    fragment: &'static str,
}

/// The rows, each read by the name a frame of it would state.
///
/// Source of the fragments: each module's own source in the standard library this runtime
/// ships, which is the text the rule is about. They are the definitions those modules are
/// written around, not anything this suite composes.
const MODULE_ROWS: &[ModuleRow] = &[
    ModuleRow {
        case: "a module at the top of the library",
        named: "os",
        fragment: "class _Environ(",
    },
    ModuleRow {
        case: "a module inside a package of the library",
        named: "json.decoder",
        fragment: "class JSONDecoder(",
    },
    ModuleRow {
        case: "a package's own module, named by the package",
        named: "json",
        fragment: "def dumps(",
    },
    ModuleRow {
        case: "the formatter a traceback is rendered by",
        named: "traceback",
        fragment: "def format_exception(",
    },
    ModuleRow {
        case: "a module written as a path rather than as a dotted name",
        named: "logging/__init__.py",
        fragment: "class Logger(",
    },
    ModuleRow {
        case: "the largest module the library holds",
        named: "pydoc_data.topics",
        fragment: "topics = {",
    },
];

/// A name the library holds no module under, which is answered with no text at all.
const UNHELD_MODULE: &str = "not_a_standard_library_module";

/// The handler the library rows run: it asks the execution environment for each named module's
/// own source and reports what it can tell about that text from inside the guest — its length,
/// whether it COMPILES as Python, and which of the rows' fragments it carries — so the
/// assertion stands on the text the guest really got.
const LIBRARY_HANDLER: &str = r#"
import sys


def lambda_handler(event, context):
    host = sys.modules["_lambda_host"]
    reported = {}
    for asked in event["modules"]:
        named = asked["named"]
        source = host.library_source(named)
        again = host.library_source(named)
        compiles = True
        try:
            compile(source, named, "exec")
        except SyntaxError:
            compiles = False
        reported[asked["at"]] = {
            "length": len(source),
            "compiles": compiles,
            "stable": source == again,
            "holds": [
                fragment for fragment in event["fragments"] if fragment in source
            ],
        }
    return {"reported": reported}
"#;

#[tokio::test]
async fn every_library_module_is_answered_with_its_own_whole_source() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let suite = "a handler asking the environment for the source of a library module";
    let router = emulator();
    let function = "embedded-library-source-reader";
    deploy(&router, suite, function, LIBRARY_HANDLER).await;

    let fragments: Vec<&str> = MODULE_ROWS.iter().map(|row| row.fragment).collect();
    let asked: Vec<Value> = MODULE_ROWS
        .iter()
        .enumerate()
        .map(|(at, row)| json!({ "at": at.to_string(), "named": row.named }))
        .chain(std::iter::once(
            json!({ "at": "unheld", "named": UNHELD_MODULE }),
        ))
        .collect();

    let answered = invoked(
        &router,
        suite,
        function,
        &json!({ "modules": asked, "fragments": fragments }),
    )
    .await;
    let reported = answered["reported"].clone();

    for (at, row) in MODULE_ROWS.iter().enumerate() {
        let case = row.case;
        let got = reported[at.to_string()].clone();
        assert!(
            got.is_object(),
            "case {case:?}: expected the handler to report {:?}, got {got:?}",
            row.named
        );
        let length = got["length"].as_u64().unwrap_or_default();
        assert!(
            length > 0,
            "case {case:?}: expected the module {:?} to be answered with its own source, got \
             {length} characters",
            row.named
        );
        assert_eq!(
            got["compiles"],
            json!(true),
            "case {case:?}: expected the {length} characters answered for {:?} to compile as \
             the Python that module is written in",
            row.named
        );
        assert_eq!(
            got["stable"],
            json!(true),
            "case {case:?}: expected the same text on a second read of {:?}",
            row.named
        );
        let holds: Vec<&str> = got["holds"]
            .as_array()
            .map(|held| held.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        assert!(
            holds.contains(&row.fragment),
            "case {case:?}: expected the source of {:?} to carry {:?}, got the fragment(s) \
             {holds:?} in {length} characters",
            row.named,
            row.fragment
        );
        // Sliced at exactly its own bounds: the text of one module carries no other row's
        // definition, which a stream read at the wrong offsets would hand over.
        for other in MODULE_ROWS {
            if other.named == row.named
                || other.fragment == row.fragment
                // A package's own module is a part of the package, so the package row and the
                // module row of one package are not held against each other.
                || other.named.starts_with(row.named)
                || row.named.starts_with(other.named)
            {
                continue;
            }
            assert!(
                !holds.contains(&other.fragment),
                "case {case:?}: expected the source of {:?} to carry nothing of {:?}, got the \
                 fragment(s) {holds:?}",
                row.named,
                other.named
            );
        }
    }

    let unheld = reported["unheld"].clone();
    assert_eq!(
        unheld["length"],
        json!(0),
        "case {UNHELD_MODULE:?}: expected no source for a name the library holds no module \
         under, got {unheld:?}"
    );
}

/// One model row: the service token a client is built with, an operation that service's own
/// model declares, and why the row is here.
struct ModelRow {
    case: &'static str,
    token: &'static str,
    method: &'static str,
}

/// The rows, spanning the embedded models from the largest this crate carries to one of the
/// smallest, and four protocols with it.
///
/// Source of each operation: the service's own Smithy model, the same file this crate embeds
/// the wire facts of — `DescribeInstances` is declared by Amazon EC2's model, `ListBuckets` by
/// Amazon S3's, `SendMessage` by Amazon SQS's, `GetRestApis` by API Gateway's and
/// `GetCallerIdentity` by AWS STS's.
const MODEL_ROWS: &[ModelRow] = &[
    ModelRow {
        case: "the largest model this crate embeds, over the EC2 query protocol",
        token: "ec2",
        method: "describe_instances",
    },
    ModelRow {
        case: "a large model over the XML protocol",
        token: "s3",
        method: "list_buckets",
    },
    ModelRow {
        case: "a model over the AWS JSON protocol",
        token: "sqs",
        method: "send_message",
    },
    ModelRow {
        case: "a model over the REST JSON protocol",
        token: "apigateway",
        method: "get_rest_apis",
    },
    ModelRow {
        case: "one of the smallest models this crate embeds, over the query protocol",
        token: "sts",
        method: "get_caller_identity",
    },
];

/// A client method naming no operation any service's model declares: a token whose model was
/// really read reports it as a method the client does not carry.
const UNMODELLED_METHOD: &str = "no_such_operation_exists";

/// The class an SDK reports a method its client does not carry as.
const MISSING_ATTRIBUTE: &str = "AttributeError";

/// The handler the model rows run: it builds a client for the token the event names, calls the
/// method it names, and reports WHAT the SDK did about it — which is the SDK answering out of
/// that service's own model.
const MODEL_HANDLER: &str = r#"
import boto3
import botocore.exceptions


def lambda_handler(event, context):
    reported = {}
    for probe in event["probes"]:
        client = boto3.client(probe["token"])
        try:
            getattr(client, probe["method"])()
        except AttributeError as error:
            reported[probe["at"]] = {"raised": "AttributeError", "sentence": str(error)}
        except BaseException as error:
            reported[probe["at"]] = {"raised": type(error).__name__}
        else:
            reported[probe["at"]] = {"raised": None}
    return {"reported": reported}
"#;

#[tokio::test]
async fn every_embedded_model_binds_the_operations_it_declares() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let suite = "a handler building a client for each service whose model this crate embeds";
    let router = emulator();
    let function = "embedded-model-client-builder";
    deploy(&router, suite, function, MODEL_HANDLER).await;

    let mut probes: Vec<Value> = Vec::new();
    for (at, row) in MODEL_ROWS.iter().enumerate() {
        probes.push(json!({ "at": format!("declared-{at}"), "token": row.token, "method": row.method }));
        probes.push(json!({
            "at": format!("undeclared-{at}"),
            "token": row.token,
            "method": UNMODELLED_METHOD,
        }));
    }

    let answered = invoked(&router, suite, function, &json!({ "probes": probes })).await;
    let reported = answered["reported"].clone();

    for (at, row) in MODEL_ROWS.iter().enumerate() {
        let case = row.case;
        let declared = reported[format!("declared-{at}")].clone();
        assert!(
            declared.is_object(),
            "case {case:?}: expected the handler to report the call to {:?}, got {declared:?}",
            row.method
        );
        assert_ne!(
            declared["raised"].as_str(),
            Some(MISSING_ATTRIBUTE),
            "case {case:?}: expected the client for {:?} to carry {:?}, the operation its own \
             model declares, got {declared:?}",
            row.token,
            row.method
        );
        let undeclared = reported[format!("undeclared-{at}")].clone();
        assert_eq!(
            undeclared["raised"].as_str(),
            Some(MISSING_ATTRIBUTE),
            "case {case:?}: expected the model of {:?} to be read and {UNMODELLED_METHOD:?} \
             reported as a method the client does not carry, got {undeclared:?}",
            row.token
        );
        let sentence = undeclared["sentence"].as_str().unwrap_or_default();
        assert!(
            sentence.ends_with(&format!("has no attribute '{UNMODELLED_METHOD}'")),
            "case {case:?}: expected the sentence to name the method asked for, got \
             {sentence:?}"
        );
    }
}
