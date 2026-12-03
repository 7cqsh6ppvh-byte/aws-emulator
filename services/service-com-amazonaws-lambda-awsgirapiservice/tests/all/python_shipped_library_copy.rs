// SPDX-License-Identifier: CC0-1.0

//! WHICH copy of a library a `python3.x` handler imports when the function SHIPS one of its
//! own, end to end over the wire: Lambda and Amazon S3 on one engine, functions whose
//! deployment package (or layer) carries a copy of a module the runtime also supplies, and the
//! objects their handlers wrote read back where a client reads them.
//!
//! RULE: a module a mount of the function's own files ships under a path the runtime's own
//! library also holds is imported from that mount, as a managed runtime's `sys.path` order
//! says — and where that copy cannot be imported in this runtime, because it raises or because
//! its import is not done inside the span one is given, the runtime's own copy of the module
//! serves the name instead, at the path the shipped copy occupies. What the runtime supplies
//! under such a name is an implementation written over this emulator's own seams rather than
//! the published source, so the shipped copy is the only copy of it this interpreter has to
//! compile and run: a function that ships its own copy of the AWS SDK — the documented Python
//! packaging path — is served either way, by its own copy where that one runs and by this
//! runtime's where it cannot. The fallback is the whole library's: from the first copy that
//! could not be imported, every module both sides hold is the runtime's.
//!
//! The rows differ along what the rule generalises over: whether the function ships a copy at
//! all, WHY a shipped copy is not the one serving it (it raises, or its own import chain cannot
//! be compiled and run inside the span), WHICH mount ships it (the deployment package, a
//! layer), and the two cases the rule leaves alone — a shipped copy this interpreter can
//! import, and a shipped module the runtime supplies nothing under. Every row RUNS the SDK:
//! each handler writes an object and reads another one back through `boto3`, and the last
//! assertions read every object back through Amazon S3's own API, so a row whose SDK answered
//! without doing the work fails here.
//!
//! The suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call, router_on};
use crate::invoke_request_id::{is_host_bound, one_invocation_stream_at_a_time};
use crate::node_invoke_run::package;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where `PublishLayerVersion` is bound.
const LAYERS_URI: &str = "/2018-10-31/layers";

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` every function of this suite is configured with.
const RUNTIME: &str = "python3.13";

/// The bucket every handler of this suite reads and writes.
const BUCKET: &str = "shipped-library-copies";

/// The object the suite itself writes, which every handler reads back through its SDK.
const RUNNER_KEY: &str = "runner.txt";

/// Its bytes.
const RUNNER_BODY: &str = "written by the runner";

/// The directory the runtime keeps its own modules under, which is what a module of its own
/// library reports as its file when the function ships no copy of it.
const RUNTIME_ROOT: &str = "/var/runtime";

/// The directory the deployment package is mounted at.
const TASK_ROOT: &str = "/var/task";

/// The directory a layer's content is extracted under.
const LAYER_ROOT: &str = "/opt";

/// How many times a row re-drives its invocation while the answer reports one of this test
/// binary's own host bounds rather than a run.
const HOST_BOUND_ATTEMPTS: usize = 4;

/// Lambda and Amazon S3 over ONE shared engine, as `core/router/src/lib.rs` mounts them: the
/// SDK call a handler makes is dispatched back into this same router, so the objects it writes
/// are the objects this suite reads.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// One Amazon S3 call made as a CLIENT makes one — path-style, signed for `s3` — answering its
/// status and its body.
async fn s3(router: &MultiServiceRouter, method: &str, uri: &str, body: &[u8]) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/s3/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// The handler every function of this suite runs: it RUNS the SDK — one write and one read —
/// and reports, for each module the row asks about, the file it was imported from and the
/// marker a shipped copy of it defines.
const HANDLER_SOURCE: &str = r#"
import importlib

import boto3
import botocore


def handler(event, context):
    s3 = boto3.client("s3")
    written = s3.put_object(
        Bucket=event["bucket"],
        Key=event["put_key"],
        Body=event["put_body"].encode("utf-8"),
        ContentType="text/plain",
    )
    read = s3.get_object(Bucket=event["bucket"], Key=event["get_key"])
    imported = {}
    for name in event.get("report") or []:
        module = importlib.import_module(name)
        imported[name] = {
            "file": getattr(module, "__file__", None),
            "marker": getattr(module, "MARKER", None),
        }
    return {
        "imported": imported,
        "read": read["Body"].read().decode("utf-8"),
        "etag": written["ETag"],
    }
"#;

/// A copy of the SDK's upper half whose own import RAISES in this runtime, the way a published
/// distribution's does when a module it needs is not there.
const RAISING_BOTO3: &str = "import boto3.native_support\n\nMARKER = 'the package'\n";

/// The same for the lower half, raising the other way an import does: a name the module it
/// imports from does not have.
const RAISING_BOTOCORE: &str = "from botocore.vendored import native\n\nMARKER = 'the package'\n";

/// A copy of a module of the SDK's own installation that this interpreter imports without
/// trouble, which therefore keeps winning over the runtime's.
const WORKING_JMESPATH: &str = "MARKER = 'the package'\n\n\ndef search(*_args):\n    return None\n";

/// A module of the function's own that the runtime supplies nothing under, which the rule
/// leaves alone.
const OWN_MODULE: &str = "MARKER = 'the package'\n";

/// How many modules the chain of the row whose shipped copy cannot be compiled and run inside
/// the span holds, and how large each is.
///
/// Far more work than the span allows on any host: the import is ABANDONED when the span is
/// spent, so a chain this long costs the row the span and not the chain — the modules past the
/// one the span ran out in are never read. A faster host therefore gets further down the chain
/// and reaches the same fallback.
const CHAIN_MODULES: usize = 600;

/// The size of each of those modules, in bytes.
const CHAIN_MODULE_BYTES: usize = 20 * 1024;

/// The entries of a deployment package whose copy of the SDK's lower half is a chain of modules
/// too long to compile and run inside the span such an import is given.
fn an_unfinishable_copy() -> Vec<(String, String)> {
    let mut entries = vec![
        (
            "boto3/__init__.py".to_string(),
            "import botocore\n\nMARKER = 'the package'\n".to_string(),
        ),
        (
            "botocore/__init__.py".to_string(),
            "import botocore.part0\n\nMARKER = 'the package'\n".to_string(),
        ),
    ];
    for index in 0..CHAIN_MODULES {
        let mut source = if index + 1 < CHAIN_MODULES {
            format!("import botocore.part{}\n", index + 1)
        } else {
            String::new()
        };
        while source.len() < CHAIN_MODULE_BYTES {
            source.push_str(&format!(
                "def step_{}_{index}(value):\n    return value + {index}\n",
                source.len()
            ));
        }
        entries.push((format!("botocore/part{index}.py"), source));
    }
    entries
}

/// One row: the function it creates, what its package and its layer ship, which modules the
/// handler reports, and where each of those must have been imported from.
struct Row {
    case: &'static str,
    /// The function's name, which is also the key its handler writes.
    name: &'static str,
    /// The entries of its deployment package, beside the handler's own module.
    package: Vec<(String, String)>,
    /// The entries of a layer the function carries, when the row ships one there.
    layer: Vec<(String, String)>,
    /// What the handler reports, and the file and marker each must carry.
    imported: Value,
}

/// The catalog.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a function that ships no copy of its own",
            name: "shipped-library-none",
            package: vec![],
            layer: vec![],
            imported: json!({
                "boto3": { "file": format!("{RUNTIME_ROOT}/boto3/__init__.py"), "marker": null },
                "botocore": {
                    "file": format!("{RUNTIME_ROOT}/botocore/__init__.py"),
                    "marker": null,
                },
            }),
        },
        Row {
            case: "a package whose own copy of the SDK raises when it is imported",
            name: "shipped-library-raises",
            package: vec![
                ("boto3/__init__.py".to_string(), RAISING_BOTO3.to_string()),
                (
                    "botocore/__init__.py".to_string(),
                    RAISING_BOTOCORE.to_string(),
                ),
            ],
            layer: vec![],
            // The runtime's own copy serves both, at the path the package's copy occupies —
            // and nothing of the package's copy ran, so neither carries its marker.
            imported: json!({
                "boto3": { "file": format!("{TASK_ROOT}/boto3/__init__.py"), "marker": null },
                "botocore": {
                    "file": format!("{TASK_ROOT}/botocore/__init__.py"),
                    "marker": null,
                },
            }),
        },
        Row {
            case: "a package whose own copy of the SDK cannot be imported inside the span",
            name: "shipped-library-unfinishable",
            package: an_unfinishable_copy(),
            layer: vec![],
            imported: json!({
                "boto3": { "file": format!("{TASK_ROOT}/boto3/__init__.py"), "marker": null },
                "botocore": {
                    "file": format!("{TASK_ROOT}/botocore/__init__.py"),
                    "marker": null,
                },
            }),
        },
        Row {
            case: "a package whose own copies this interpreter imports, and its own module",
            name: "shipped-library-works",
            package: vec![
                (
                    "jmespath/__init__.py".to_string(),
                    WORKING_JMESPATH.to_string(),
                ),
                ("support.py".to_string(), OWN_MODULE.to_string()),
            ],
            layer: vec![],
            // Nothing fell back, so the SDK is still the runtime's own and the two copies the
            // package ships are the ones imported.
            imported: json!({
                "boto3": { "file": format!("{RUNTIME_ROOT}/boto3/__init__.py"), "marker": null },
                "jmespath": {
                    "file": format!("{TASK_ROOT}/jmespath/__init__.py"),
                    "marker": "the package",
                },
                "support": { "file": format!("{TASK_ROOT}/support.py"), "marker": "the package" },
            }),
        },
        Row {
            case: "a layer whose own copy of the SDK raises when it is imported",
            name: "shipped-library-layer",
            package: vec![],
            layer: vec![(
                "python/boto3/__init__.py".to_string(),
                RAISING_BOTO3.to_string(),
            )],
            imported: json!({
                // The runtime's own copy, at the path the LAYER's copy occupies.
                "boto3": {
                    "file": format!("{LAYER_ROOT}/python/boto3/__init__.py"),
                    "marker": null,
                },
                "botocore": {
                    "file": format!("{RUNTIME_ROOT}/botocore/__init__.py"),
                    "marker": null,
                },
            }),
        },
    ]
}

/// The base64 an archive holding `entries` travels as, which is what a `ZipFile` member
/// carries.
fn zip_file(entries: &[(String, String)]) -> String {
    let borrowed: Vec<(&str, &str)> = entries
        .iter()
        .map(|(path, source)| (path.as_str(), source.as_str()))
        .collect();
    base64::engine::general_purpose::STANDARD.encode(package(&borrowed))
}

/// Publish one layer version holding `entries`, answering its version ARN.
async fn publish_layer(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    entries: &[(String, String)],
) -> String {
    let published = call(
        router,
        "POST",
        &format!("{LAYERS_URI}/{name}/versions"),
        &json!({
            "Content": { "ZipFile": zip_file(entries) },
            "CompatibleRuntimes": [RUNTIME],
        }),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "case {case:?}: expected PublishLayerVersion to answer 201, got {} {}",
        published.status,
        published.text()
    );
    published.json()["LayerVersionArn"]
        .as_str()
        .expect("the published version's ARN")
        .to_string()
}

/// Create the function one row describes, with the handler's own module beside whatever the row
/// ships.
async fn create_function(router: &MultiServiceRouter, row: &Row) {
    let mut entries = vec![("index.py".to_string(), HANDLER_SOURCE.to_string())];
    entries.extend(row.package.iter().cloned());
    let layers: Vec<String> = if row.layer.is_empty() {
        vec![]
    } else {
        vec![publish_layer(router, row.case, row.name, &row.layer).await]
    };
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": row.name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": 30,
            "MemorySize": 512,
            "Layers": layers,
            "Code": { "ZipFile": zip_file(&entries) },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {:?}: expected CreateFunction to answer 201, got {} {}",
        row.case,
        created.status,
        created.text()
    );
}

/// What one row's invocation answered, or `None` when the run was ended by a bound this whole
/// test binary shares rather than by anything the row asked for.
async fn answered(router: &MultiServiceRouter, row: &Row) -> Option<Value> {
    let event = json!({
        "bucket": BUCKET,
        "put_key": format!("{}.txt", row.name),
        "put_body": format!("written by {}", row.name),
        "get_key": RUNNER_KEY,
        "report": row.imported.as_object().map(|held| held.keys().collect::<Vec<_>>()),
    });
    let uri = format!("{FUNCTIONS_URI}/{}/invocations", row.name);
    let mut answer = call(router, "POST", &uri, &event).await;
    for _ in 1..HOST_BOUND_ATTEMPTS {
        if !is_host_bound(answer.status, &answer.text()) {
            break;
        }
        answer = call(router, "POST", &uri, &event).await;
    }
    if is_host_bound(answer.status, &answer.text()) {
        return None;
    }
    assert_eq!(
        answer.status,
        200,
        "case {:?}: expected HTTP 200 from Invoke, got {} {}",
        row.case,
        answer.status,
        answer.text()
    );
    let failed = answer.header("x-amz-function-error");
    assert_eq!(
        failed, None,
        "case {:?}: expected the handler to run to completion, got {failed:?} with {}",
        row.case,
        answer.text()
    );
    Some(answer.json())
}

/// Every row, driven end to end: each function's handler imports what its row ships, runs the
/// SDK against Amazon S3, and reports where each module came from.
#[tokio::test]
async fn a_shipped_copy_of_a_module_the_runtime_supplies_is_imported_or_falls_back_to_it() {
    let _stream = one_invocation_stream_at_a_time().await;
    let case = "a function shipping its own copy of a module the runtime supplies";
    let router = emulator();

    let (created, body) = s3(&router, "PUT", &format!("/{BUCKET}"), b"").await;
    assert_eq!(
        created, 200,
        "case {case:?}: expected CreateBucket to answer 200, got {created} ({body})"
    );
    let (written, body) = s3(
        &router,
        "PUT",
        &format!("/{BUCKET}/{RUNNER_KEY}"),
        RUNNER_BODY.as_bytes(),
    )
    .await;
    assert_eq!(
        written, 200,
        "case {case:?}: expected PutObject to answer 200, got {written} ({body})"
    );

    let rows = rows();
    // Every function is created first, so the provisioning spans of all of them run together
    // rather than one after another.
    for row in &rows {
        create_function(&router, row).await;
    }
    let mut read = 0_usize;
    for row in &rows {
        await_function_active(&router, row.case, row.name).await;
        let Some(payload) = answered(&router, row).await else {
            continue;
        };
        read += 1;
        assert_eq!(
            payload["imported"], row.imported,
            "case {:?}: expected the modules to be imported from {}, got {payload}",
            row.case, row.imported
        );
        // The SDK the row ended up with is one that WORKS: the handler read the runner's own
        // object through it, and the write it made carries the entity tag the service answered.
        assert_eq!(
            payload["read"],
            json!(RUNNER_BODY),
            "case {:?}: expected the handler to read the runner's object through its SDK, got \
             {payload}",
            row.case
        );
        let etag = payload["etag"].as_str().unwrap_or_default();
        assert!(
            etag.starts_with('"') && etag.ends_with('"'),
            "case {:?}: expected the quoted entity tag the service answers, got {payload}",
            row.case
        );
    }
    assert_eq!(
        read,
        rows.len(),
        "case {case:?}: expected every row to be answered by a run, got {read} of {}",
        rows.len()
    );

    // And what Amazon S3 ITSELF holds: every handler's own object, read where a client reads
    // it, so a row whose SDK answered without writing anything fails here.
    for row in &rows {
        let (status, held) = s3(
            &router,
            "GET",
            &format!("/{BUCKET}/{}.txt", row.name),
            b"",
        )
        .await;
        assert_eq!(
            (status, held.as_str()),
            (200, format!("written by {}", row.name).as_str()),
            "case {:?}: expected Amazon S3 to serve the object this handler wrote, got {status} \
             ({held})",
            row.case
        );
    }
}
