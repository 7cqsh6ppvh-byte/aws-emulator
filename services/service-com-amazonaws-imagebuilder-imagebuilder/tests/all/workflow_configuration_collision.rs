// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the create-collision rule `CreateWorkflow` follows: when a
//! repeat of one name and version mints the NEXT build version, and when it is refused
//! because the resource it would create already exists.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is what
//! a signed AWS SDK request observes.
//!
//! The rule under test, from this operation's own documentation: "If a workflow with the same
//! name and semantic version already exists, and your request changes its configuration,
//! Image Builder creates a new build version. If the configuration is identical to the latest
//! build version, the request fails because that workflow configuration already exists." The
//! refusal is the create-collision error this service states every such repeat in
//! (`ResourceAlreadyExistsException`, a client error at HTTP 400 —
//! `smithy_query(query="shape",shape="ResourceAlreadyExistsException")`), and it names the
//! build version that already holds the configuration, which is the identity a caller needs
//! in order to take the already-exists path. The comparison is against the LATEST build
//! version alone, and nothing is written for a refused create.
//!
//! The rows span what the rule generalises over: which member of the configuration a create
//! changes (the document, the change description, the tags, the KMS key), a configuration an
//! OLDER build still holds, a request that asks only for validation (`dryRun`), the stage
//! (`type`) and the version a workflow's identity also carries, and the Region the call is
//! signed for. The names and versions are the rows' own, not one recorded call's.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every row but the cross-Region one signs for.
const REGION: &str = "us-west-2";

/// A second Region, so the rule is shown to hold per Region: a regional endpoint holds its
/// own resources, so the same configuration there is a first build version of its own.
const OTHER_REGION: &str = "eu-west-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The name every row creates under, as the request carries it.
const NAME: &str = "Collision Flow";

/// The normalized form of that name, which its ARN carries.
const NORMALIZED: &str = "collision-flow";

/// The version every row but the other-version one creates at.
const VERSION: &str = "1.0.0";

/// A workflow document declaring one step: the steps are the process Image Builder runs, so
/// this is the smallest document this service accepts.
const PLAIN_DOCUMENT: &str = concat!(
    "name: BuildImage\n",
    "schemaVersion: 1.0\n",
    "steps:\n",
    "  - name: LaunchBuildInstance\n",
    "    action: LaunchInstance\n",
    "    onFailure: Abort\n",
);

/// A second document, so a row can change the configuration's document and nothing else.
const OTHER_DOCUMENT: &str = concat!(
    "name: BuildImage\n",
    "schemaVersion: 1.0\n",
    "steps:\n",
    "  - name: LaunchOtherInstance\n",
    "    action: LaunchInstance\n",
    "    onFailure: Continue\n",
);

/// The error this service refuses a create whose resource already exists with.
const RESOURCE_ALREADY_EXISTS: &str = "ResourceAlreadyExistsException";

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
}

/// A request signed for `imagebuilder` in `region` — the signal the router routes on and the
/// handlers read the Region from.
fn request(
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{region}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call in `region`, with the error shape the header names
/// folded into the body so one accessor reads either.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(region, method, uri, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The text one member of a body carries.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// The error shape a refusal names, reduced to its shape name.
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .expect("a non-empty error type")
        .to_string()
}

/// The ARN one build version of a workflow carries.
fn build_arn(region: &str, stage: &str, version: &str, build: u32) -> String {
    format!("arn:aws:imagebuilder:{region}:{ACCOUNT}:workflow/{stage}/{NORMALIZED}/{version}/{build}")
}

/// The version ARN (no build number) one name and version pair carries.
fn version_arn(region: &str, stage: &str, version: &str) -> String {
    format!("arn:aws:imagebuilder:{region}:{ACCOUNT}:workflow/{stage}/{NORMALIZED}/{version}")
}

/// What one create is answered with.
enum Expect {
    /// The build number the create mints: its configuration differs from the latest build
    /// version of that stage, name and version (or there is none yet).
    Minted(u32),
    /// The build number of the build version that already holds this configuration, which the
    /// refusal names.
    AlreadyExists(u32),
}

/// One create in the script, and what the rule says it is answered with.
struct Row {
    /// What this row is, named in every assertion it makes.
    case: &'static str,
    region: &'static str,
    /// The stage, as the modelled `WorkflowType` spells it.
    workflow_type: &'static str,
    /// The stage segment its ARN carries, which is that value in lower case.
    stage: &'static str,
    version: &'static str,
    /// The members this row carries beside the required ones — what makes its configuration
    /// the one it is.
    extra: fn() -> Value,
    /// Whether this row asks only for validation.
    dry_run: bool,
    expect: Expect,
}

/// The request body a row carries, under a token of its own so each create is its own
/// request and the idempotency receipt never answers for it.
fn body(row: &Row, token: &str) -> Value {
    let mut request = Map::new();
    request.insert("name".to_string(), json!(NAME));
    request.insert("semanticVersion".to_string(), json!(row.version));
    request.insert("type".to_string(), json!(row.workflow_type));
    request.insert("data".to_string(), json!(PLAIN_DOCUMENT));
    request.insert("clientToken".to_string(), json!(token));
    if row.dry_run {
        request.insert("dryRun".to_string(), json!(true));
    }
    if let Value::Object(extra) = (row.extra)() {
        for (member, value) in extra {
            request.insert(member, value);
        }
    }
    Value::Object(request)
}

/// The script every row of the table runs, in order: the store accumulates, so each row's
/// answer is about the builds the rows before it left.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the first create of this configuration",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({}),
            dry_run: false,
            expect: Expect::Minted(1),
        },
        // The rule itself: the same configuration again, under a token of its own, is the
        // resource that already exists rather than a second build of it.
        Row {
            case: "a repeat of the latest configuration",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({}),
            dry_run: false,
            expect: Expect::AlreadyExists(1),
        },
        // A dry run reports the outcome the real create would have had, which for this
        // configuration is that refusal.
        Row {
            case: "a repeat that asks only for validation",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({}),
            dry_run: true,
            expect: Expect::AlreadyExists(1),
        },
        // "your request changes its configuration" — one member is enough, whichever it is.
        Row {
            case: "a create changing the change description",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({ "changeDescription": "the second build" }),
            dry_run: false,
            expect: Expect::Minted(2),
        },
        Row {
            case: "a repeat of the latest configuration, now that build 2 holds it",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({ "changeDescription": "the second build" }),
            dry_run: false,
            expect: Expect::AlreadyExists(2),
        },
        // The comparison is against the LATEST build version alone: a configuration an older
        // build still holds is a change from the latest one, so it mints a build of its own.
        Row {
            case: "a create carrying build 1's configuration, which is no longer the latest",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({}),
            dry_run: false,
            expect: Expect::Minted(3),
        },
        Row {
            case: "a create changing the document",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({ "data": OTHER_DOCUMENT }),
            dry_run: false,
            expect: Expect::Minted(4),
        },
        Row {
            case: "a create changing the tags",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({ "tags": { "Owner": "platform" } }),
            dry_run: false,
            expect: Expect::Minted(5),
        },
        Row {
            case: "a create changing the KMS key",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({ "kmsKeyId": "alias/aws/imagebuilder" }),
            dry_run: false,
            expect: Expect::Minted(6),
        },
        // The stage and the version are part of a workflow's identity, so the same
        // configuration under either is a first build version of its own.
        Row {
            case: "the same configuration at another stage",
            region: REGION,
            workflow_type: "TEST",
            stage: "test",
            version: VERSION,
            extra: || json!({}),
            dry_run: false,
            expect: Expect::Minted(1),
        },
        Row {
            case: "the same configuration at another version",
            region: REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: "2.4.0",
            extra: || json!({}),
            dry_run: false,
            expect: Expect::Minted(1),
        },
        // And so is the Region: a regional endpoint holds only its own resources.
        Row {
            case: "the same configuration in another Region",
            region: OTHER_REGION,
            workflow_type: "BUILD",
            stage: "build",
            version: VERSION,
            extra: || json!({}),
            dry_run: false,
            expect: Expect::Minted(1),
        },
    ]
}

#[tokio::test]
async fn a_create_whose_configuration_the_latest_build_holds_is_refused_as_already_existing() {
    let router = emulator();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let token = format!("collision-token-{index}");
        let (status, answered) = call_in(
            &router,
            row.region,
            "PUT",
            "/CreateWorkflow",
            Some(&body(row, &token)),
        )
        .await;
        match row.expect {
            Expect::Minted(build) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200, got {status} with {answered}"
                );
                let expected = build_arn(row.region, row.stage, row.version, build);
                let minted = text(case, &answered, "workflowBuildVersionArn");
                assert_eq!(
                    minted, expected,
                    "case {case:?}: expected the build version {expected:?}, got {minted:?}"
                );
            }
            Expect::AlreadyExists(build) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with {answered}"
                );
                let code = error_code(case, &answered);
                assert_eq!(
                    code, RESOURCE_ALREADY_EXISTS,
                    "case {case:?}: expected {RESOURCE_ALREADY_EXISTS:?}, got {code:?} with \
                     {answered}"
                );
                let holder = build_arn(row.region, row.stage, row.version, build);
                let message = text(case, &answered, "message");
                assert_eq!(
                    message,
                    format!("The following resource 'Workflow' already exists: '{holder}'."),
                    "case {case:?}: expected the refusal to name the build version that holds \
                     the configuration, got {message:?}"
                );
            }
        }
    }

    // Nothing a refused create would have written is in the store: the build stage of this
    // name and version holds exactly the builds the minting rows made, and the refusals
    // neither added a build nor consumed a build number.
    let case = "the build versions the script left";
    let (status, listed) = call_in(
        &router,
        REGION,
        "POST",
        "/ListWorkflowBuildVersions",
        Some(&json!({ "workflowVersionArn": version_arn(REGION, "build", VERSION) })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {listed}"
    );
    let mut held: Vec<String> = listed
        .get("workflowSummaryList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a workflowSummaryList in {listed}"))
        .iter()
        .map(|entry| text(case, entry, "arn"))
        .collect();
    held.sort();
    let mut expected: Vec<String> = (1..=6)
        .map(|build| build_arn(REGION, "build", VERSION, build))
        .collect();
    expected.sort();
    assert_eq!(
        held, expected,
        "case {case:?}: expected exactly the builds the minting rows made, got {held:?}"
    );
}

#[tokio::test]
async fn a_retry_of_one_request_answers_the_original_response_rather_than_the_collision() {
    let router = emulator();
    let row = &rows()[0];

    // The idempotency token is settled BEFORE the configuration is compared: "If you retry a
    // request with the same client token, Image Builder returns the original response without
    // running the operation again" — so one request sent twice is the original response, not
    // the already-exists refusal a DIFFERENT request carrying the same configuration earns.
    let sent = body(row, "retried-collision-token");
    let case = "the first create";
    let (status, created) = call_in(&router, REGION, "PUT", "/CreateWorkflow", Some(&sent)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {created}"
    );
    let minted = text(case, &created, "workflowBuildVersionArn");

    let case = "the retry of that same request";
    let (status, retried) = call_in(&router, REGION, "PUT", "/CreateWorkflow", Some(&sent)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {retried}"
    );
    let answered = text(case, &retried, "workflowBuildVersionArn");
    assert_eq!(
        answered, minted,
        "case {case:?}: expected the original response naming {minted:?}, got {answered:?}"
    );
}
