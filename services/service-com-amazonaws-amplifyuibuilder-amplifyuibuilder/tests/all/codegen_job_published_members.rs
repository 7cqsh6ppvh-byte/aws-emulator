// SPDX-License-Identifier: CC0-1.0

//! What a reported codegen job carries is read OFF the stored record — including the two
//! members a code generation run publishes.
//!
//! The rule under test: the stored codegen-job record is the single source of the
//! `CodegenJob` that `StartCodegenJob` and `GetCodegenJob` report, so every member the
//! shape declares is read from a field of that record and none is decided by the
//! projection. The two members a RUN fills are among them — `CodegenJob$asset` ("the
//! `CodegenJobAsset` to use for the code generation job") and `CodegenJob$dependencies`
//! ("lists the dependency packages that may be required for the project code to run"),
//! from `smithy_query(query="shape", shape="CodegenJob")`. So a job whose record
//! published neither reports neither, and a job whose record carries either reports
//! exactly what it carries, down to the optional members of `CodegenJobAsset` and
//! `CodegenDependency`.
//!
//! This emulator runs no Amplify UI code generator, so no job it starts ever publishes an
//! artifact — `codegen_job_lifecycle.rs` pins that outcome end to end, and every case here
//! re-checks it for the job it starts. What a record that DOES carry a published outcome
//! reports is the projection's own rule, and it is asserted by writing that outcome onto
//! the stored record — this service's own store — and then reading the job back over HTTP,
//! through both readers of a job: `GetCodegenJob`, and the `StartCodegenJob` a replayed
//! `clientToken` answers from the same record.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::ops::types::{
    CodegenDependency, CodegenJobAsset,
};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::state::service_state;
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app and backend environment every case addresses. `AppId` is
/// `@length(min: 1, max: 20)` with pattern `^d[a-z0-9]+$`.
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";

/// The members of a reported job that neither the clock nor this suite's write moves, so a
/// case can assert they came back unchanged while the two members under test changed.
const STABLE_MEMBERS: &[&str] = &[
    "id",
    "appId",
    "environmentName",
    "renderConfig",
    "tags",
    "createdAt",
];

/// One emulator, with a handle on the engine the service's store lives in.
struct Probed {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn probed_emulator() -> Probed {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Probed { router, engine }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The job id the answer carries, or the empty string. `StartCodegenJob` and
    /// `GetCodegenJob` bind the `CodegenJob` to `@httpPayload`, so the body IS the job.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }

    /// One member as the wire carries it. `Value::Null` here is a MISSING member, which is
    /// what an absent `Option` must serialize to — not an explicit null.
    fn member(&self, name: &str) -> Value {
        self.body.get(name).cloned().unwrap_or(Value::Null)
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "amplifyuibuilder.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_AMPLIFYUIBUILDER);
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

fn jobs_uri() -> String {
    format!("/app/{APP_ID}/environment/{ENVIRONMENT}/codegen-jobs")
}

/// The smallest `StartCodegenJobData` the model admits: `renderConfig` is its only
/// `@required` member, and `CodegenJobRenderConfig` is a union with one variant.
fn minimal_data() -> Value {
    json!({"renderConfig": {"react": {}}})
}

async fn start(router: &MultiServiceRouter, token: Option<&str>) -> Answer {
    let uri = match token {
        Some(token) => format!("{}?clientToken={token}", jobs_uri()),
        None => jobs_uri(),
    };
    call(router, "POST", &uri, Some(minimal_data())).await
}

async fn get(router: &MultiServiceRouter, id: &str) -> Answer {
    let uri = format!("{}/{id}", jobs_uri());
    call(router, "GET", &uri, None).await
}

/// Write onto the stored record what a code generation run would have published, so the
/// projection has a record to read these two members from. Nothing else about the record
/// is touched.
fn publish(
    probed: &Probed,
    case: &str,
    id: &str,
    asset: Option<CodegenJobAsset>,
    dependencies: Option<Vec<CodegenDependency>>,
) {
    let state =
        service_state(&*probed.engine).expect("the in-memory engine carries this service's store");
    let mut store = state.lock();
    let job = store
        .codegen_job_mut(APP_ID, ENVIRONMENT, id)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds codegen job {id}"));
    job.asset = asset;
    job.dependencies = dependencies;
}

/// One dependency, spelled through the members
/// `smithy_query(query="shape", shape="CodegenDependency")` declares: `name`,
/// `supportedVersion`, `isSemVer` and `reason`, every one of them optional.
fn dependency(
    name: Option<&str>,
    supported_version: Option<&str>,
    is_sem_ver: Option<bool>,
    reason: Option<&str>,
) -> CodegenDependency {
    CodegenDependency {
        name: name.map(str::to_string),
        supported_version: supported_version.map(str::to_string),
        is_sem_ver,
        reason: reason.map(str::to_string),
    }
}

/// What one case publishes onto the record, and what the two members must then report.
struct Case {
    what: &'static str,
    asset: Option<CodegenJobAsset>,
    dependencies: Option<Vec<CodegenDependency>>,
    reported_asset: Value,
    reported_dependencies: Value,
}

/// The published outcomes the cases span. Rows differ along what the rule generalises
/// over: whether each of the two members is present at all, which of its own optional
/// members are filled, and how many entries the dependency list carries.
fn cases() -> Vec<Case> {
    vec![
        Case {
            what: "nothing published, as a job of this emulator is left",
            asset: None,
            dependencies: None,
            reported_asset: Value::Null,
            reported_dependencies: Value::Null,
        },
        Case {
            what: "an asset carrying the location its artifact is downloaded from",
            asset: Some(CodegenJobAsset {
                download_url: Some(
                    "https://127.0.0.1:9297/codegen-artifacts/d1234abcd/staging.zip".to_string(),
                ),
            }),
            dependencies: None,
            reported_asset: json!({
                "downloadUrl": "https://127.0.0.1:9297/codegen-artifacts/d1234abcd/staging.zip"
            }),
            reported_dependencies: Value::Null,
        },
        Case {
            what: "an asset whose only member, downloadUrl, is itself absent",
            asset: Some(CodegenJobAsset { download_url: None }),
            dependencies: None,
            reported_asset: json!({}),
            reported_dependencies: Value::Null,
        },
        Case {
            what: "a dependency list with no entries",
            asset: None,
            dependencies: Some(Vec::new()),
            reported_asset: Value::Null,
            reported_dependencies: json!([]),
        },
        Case {
            what: "one dependency carrying only its name",
            asset: None,
            dependencies: Some(vec![dependency(Some("aws-amplify"), None, None, None)]),
            reported_asset: Value::Null,
            reported_dependencies: json!([{"name": "aws-amplify"}]),
        },
        Case {
            what: "an asset and three dependencies, isSemVer both ways",
            asset: Some(CodegenJobAsset {
                download_url: Some("https://127.0.0.1:9297/codegen-artifacts/full.zip".to_string()),
            }),
            dependencies: Some(vec![
                dependency(
                    Some("@aws-amplify/ui-react"),
                    Some("^5.0.0"),
                    Some(true),
                    Some("the generated components import it"),
                ),
                dependency(Some("aws-amplify"), Some("6.0.1"), Some(false), None),
                dependency(None, None, None, Some("an entry naming no package")),
            ]),
            reported_asset: json!({
                "downloadUrl": "https://127.0.0.1:9297/codegen-artifacts/full.zip"
            }),
            reported_dependencies: json!([
                {
                    "name": "@aws-amplify/ui-react",
                    "supportedVersion": "^5.0.0",
                    "isSemVer": true,
                    "reason": "the generated components import it"
                },
                {"name": "aws-amplify", "supportedVersion": "6.0.1", "isSemVer": false},
                {"reason": "an entry naming no package"}
            ]),
        },
    ]
}

/// `GetCodegenJob` reports the two run-published members off the record: whatever the
/// record carries, and nothing where it carries nothing. The other members of the reported
/// job are untouched by the write, and a second read reports the same thing again.
#[tokio::test]
async fn a_reported_codegen_job_publishes_what_its_record_holds() {
    for case in cases() {
        let Case {
            what,
            asset,
            dependencies,
            reported_asset,
            reported_dependencies,
        } = case;
        let probed = probed_emulator();
        let started = start(&probed.router, None).await;
        assert_eq!(
            started.status, 200,
            "case {what:?}: StartCodegenJob must answer 200, got {} and {:?}",
            started.status, started.body
        );
        // The job this emulator starts has run nothing, so it publishes neither member —
        // whatever the case goes on to write onto its record.
        for member in ["asset", "dependencies"] {
            assert_eq!(
                started.member(member),
                Value::Null,
                "case {what:?}: a job whose run was never performed reports no {member}, got {:?}",
                started.member(member)
            );
        }
        let id = started.id();

        publish(&probed, what, &id, asset, dependencies);

        let read = get(&probed.router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {what:?}: GetCodegenJob must answer 200, got {} and {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.member("asset"),
            reported_asset,
            "case {what:?}: the reported asset is the one the record holds, expected \
             {reported_asset:?}, got {:?}",
            read.member("asset")
        );
        assert_eq!(
            read.member("dependencies"),
            reported_dependencies,
            "case {what:?}: the reported dependencies are the ones the record holds, expected \
             {reported_dependencies:?}, got {:?}",
            read.member("dependencies")
        );

        for member in STABLE_MEMBERS {
            assert_eq!(
                read.member(member),
                started.member(member),
                "case {what:?}: publishing an outcome must leave {member} alone, expected {:?}, \
                 got {:?}",
                started.member(member),
                read.member(member)
            );
        }

        // Reading a job changes nothing it reports, so the next reader sees the same two
        // members.
        let again = get(&probed.router, &id).await;
        for member in ["asset", "dependencies"] {
            assert_eq!(
                again.member(member),
                read.member(member),
                "case {what:?}: a second read reports the same {member}, expected {:?}, got {:?}",
                read.member(member),
                again.member(member)
            );
        }
    }
}

/// Both readers of one job read the same record, so the `StartCodegenJob` that a replayed
/// `@idempotencyToken` answers reports the published outcome exactly as `GetCodegenJob`
/// does — neither reader decides these members for itself.
#[tokio::test]
async fn a_replayed_start_reports_the_same_published_outcome_as_a_get() {
    for (index, case) in cases().into_iter().enumerate() {
        let Case {
            what,
            asset,
            dependencies,
            reported_asset,
            reported_dependencies,
        } = case;
        let probed = probed_emulator();
        let token = format!("token-{index}");
        let id = start(&probed.router, Some(&token)).await.id();

        publish(&probed, what, &id, asset, dependencies);

        let replayed = start(&probed.router, Some(&token)).await;
        assert_eq!(
            replayed.id(),
            id,
            "case {what:?}: one clientToken names one job, expected {id}, got {:?}",
            replayed.body["id"]
        );
        assert_eq!(
            replayed.member("asset"),
            reported_asset,
            "case {what:?}: the replayed start reports the record's asset, expected \
             {reported_asset:?}, got {:?}",
            replayed.member("asset")
        );
        assert_eq!(
            replayed.member("dependencies"),
            reported_dependencies,
            "case {what:?}: the replayed start reports the record's dependencies, expected \
             {reported_dependencies:?}, got {:?}",
            replayed.member("dependencies")
        );

        let read = get(&probed.router, &id).await;
        for member in ["asset", "dependencies"] {
            assert_eq!(
                read.member(member),
                replayed.member(member),
                "case {what:?}: the two readers of one job agree on {member}, got {:?} from the \
                 get against {:?} from the replayed start",
                read.member(member),
                replayed.member(member)
            );
        }
    }
}
