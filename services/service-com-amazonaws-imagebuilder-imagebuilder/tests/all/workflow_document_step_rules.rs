// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a `CreateWorkflow` document's STEPS have to carry, and for
//! what a create refused for one of them leaves behind.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handlers — with the emulator's own Amazon
//! S3 mounted beside imagebuilder on one engine, the way the assembled emulator runs them, so
//! a document staged with `PutObject` is the document a `uri`-named create reads.
//!
//! The rule under test: Image Builder "validates the workflow document steps" of a create
//! (`smithy_query(query="doc",shape="CreateWorkflowRequest",member="type")`), so a step field
//! whose value its own documentation does not admit — `onFailure` outside the documented
//! failure modes, `timeoutSeconds` above the maximum the step's ACTION states — makes the
//! document an invalid value of the member that carried it: HTTP 400
//! `InvalidParameterValueException` (`smithy_query(query="shape",
//! shape="InvalidParameterValueException")`: a client error, `@httpError` 400) stating the
//! carrying member and, after the reading that found it, the field addressed by its path from
//! that member with the step at its zero-based index. Nothing is minted for a refused
//! document — the build version it would have carried names no workflow — and a document
//! whose steps are admitted is stored verbatim, down to a value at the documented maximum.
//!
//! The rows span what the rule generalises over: which field of the step broke (the failure
//! mode, the wait), the form of the value (a mode no documentation names, a documented mode in
//! another case, a wait one second past the maximum, the same wait quoted as text), where the
//! offending step sits (the first step, the third of three), which member carried the document
//! (`data` inline and `uri` from the object store), and the accepted side of each rule (both
//! documented modes, a wait at the maximum, a wait of one second, a step carrying neither
//! field, and a large wait on an action that states no maximum of its own).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
///
/// Amazon S3 places a bucket created with no `LocationConstraint` in us-east-1, which is also
/// the Region imagebuilder serves a request in by default, so one Region label serves the
/// object store and the control plane alike.
const REGION: &str = "us-east-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The bucket the staged documents live in.
const BUCKET: &str = "imagebuilder-step-rules";

/// A SigV4 credential scope naming Amazon S3, which is what routes a request to the object
/// store. No authenticator is registered, so the signature is never checked; the scope is
/// what claims the request.
const S3_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/s3/aws4_request, \
     SignedHeaders=host, Signature=0000";

/// The error a value this service cannot accept for a parameter is refused with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The error a read of a resource this service holds none of answers.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The documented maximum wait of a step whose action waits for an external action: seven
/// days in seconds (AWS EC2 Image Builder user guide, workflow step actions).
const WAIT_MAXIMUM_SECONDS: i64 = 604_800;

/// Which member of the create carried the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carrier {
    /// `data`: the document inline in the request body.
    Data,
    /// `uri`: the address of an object the emulator's own Amazon S3 serves.
    Uri,
}

impl Carrier {
    /// The member as the API spells it, which is what a refusal of the document names.
    fn member(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Uri => "uri",
        }
    }
}

/// One row: a workflow document, the member that carries it, and what the create answers.
struct Row {
    case: &'static str,
    carrier: Carrier,
    document: String,
    /// The clause the refusal states after the carrying member, or `None` when the document
    /// is one this service accepts.
    finding: Option<String>,
}

/// A workflow document whose only step carries `fields` as written.
fn one_step(fields: &str) -> String {
    format!("name: StepRules\nschemaVersion: 1.0\nsteps:\n  - name: OnlyStep\n{fields}")
}

/// The whole sentence a refused document earns: the member that carried it, then the reading
/// that found the offending field and the requirement that field's value had to satisfy.
fn expected_message(member: &str, finding: &str) -> String {
    format!("The value supplied for parameter '{member}' is not valid. YAML parse error: {finding}")
}

/// The rows, each named for what makes it different from the others.
fn rows() -> Vec<Row> {
    let mut rows = vec![
        Row {
            case: "the first documented failure mode",
            carrier: Carrier::Data,
            document: one_step("    action: WaitForAction\n    onFailure: Abort\n"),
            finding: None,
        },
        Row {
            case: "the second documented failure mode",
            carrier: Carrier::Data,
            document: one_step("    action: WaitForAction\n    onFailure: Continue\n"),
            finding: None,
        },
        Row {
            case: "a step carrying neither a failure mode nor a wait",
            carrier: Carrier::Data,
            document: one_step("    action: LaunchInstance\n"),
            finding: None,
        },
        Row {
            case: "a failure mode no documentation names",
            carrier: Carrier::Data,
            document: one_step("    action: WaitForAction\n    onFailure: Shrug\n"),
            finding: Some(
                "data.steps[0].onFailure must be one of ['Abort', 'Continue']".to_string(),
            ),
        },
        Row {
            case: "a documented failure mode in another case, which is another value",
            carrier: Carrier::Data,
            document: one_step("    action: LaunchInstance\n    onFailure: CONTINUE\n"),
            finding: Some(
                "data.steps[0].onFailure must be one of ['Abort', 'Continue']".to_string(),
            ),
        },
        Row {
            case: "the third step of three carrying the offending failure mode",
            carrier: Carrier::Data,
            document: concat!(
                "name: StepRules\nschemaVersion: 1.0\nsteps:\n",
                "  - name: First\n    action: LaunchInstance\n    onFailure: Abort\n",
                "  - name: Second\n    action: WaitForAction\n    onFailure: Continue\n",
                "  - name: Third\n    action: WaitForAction\n    onFailure: Pause\n",
            )
            .to_string(),
            finding: Some(
                "data.steps[2].onFailure must be one of ['Abort', 'Continue']".to_string(),
            ),
        },
        Row {
            case: "a wait at the documented maximum",
            carrier: Carrier::Data,
            document: one_step(&format!(
                "    action: WaitForAction\n    onFailure: Abort\n    \
                 timeoutSeconds: {WAIT_MAXIMUM_SECONDS}\n"
            )),
            finding: None,
        },
        Row {
            case: "a wait of one second",
            carrier: Carrier::Data,
            document: one_step("    action: WaitForAction\n    timeoutSeconds: 1\n"),
            finding: None,
        },
        Row {
            case: "a wait one second past the documented maximum",
            carrier: Carrier::Data,
            document: one_step(&format!(
                "    action: WaitForAction\n    onFailure: Abort\n    timeoutSeconds: {}\n",
                WAIT_MAXIMUM_SECONDS + 1
            )),
            finding: Some(format!(
                "data.steps[0].timeoutSeconds must be smaller than or equal to \
                 {WAIT_MAXIMUM_SECONDS}"
            )),
        },
        Row {
            case: "a wait past the maximum, quoted as text",
            carrier: Carrier::Data,
            document: one_step(&format!(
                "    action: WaitForAction\n    timeoutSeconds: \"{}\"\n",
                WAIT_MAXIMUM_SECONDS * 2
            )),
            finding: Some(format!(
                "data.steps[0].timeoutSeconds must be smaller than or equal to \
                 {WAIT_MAXIMUM_SECONDS}"
            )),
        },
        Row {
            // The bound is the ACTION's own, so a step of an action that states no maximum
            // is not held to this one.
            case: "a long wait on an action that states no maximum of its own",
            carrier: Carrier::Data,
            document: one_step(&format!(
                "    action: LaunchInstance\n    onFailure: Abort\n    timeoutSeconds: {}\n",
                WAIT_MAXIMUM_SECONDS + 1
            )),
            finding: None,
        },
    ];
    // The carrying member is the variable half of the path: the same document, fetched from
    // the object store, is refused as the value of `uri`.
    rows.push(Row {
        case: "a fetched document whose step carries a failure mode no documentation names",
        carrier: Carrier::Uri,
        document: one_step("    action: WaitForAction\n    onFailure: Shrug\n"),
        finding: Some("uri.steps[0].onFailure must be one of ['Abort', 'Continue']".to_string()),
    });
    rows.push(Row {
        case: "a fetched document whose steps are admitted",
        carrier: Carrier::Uri,
        document: one_step("    action: WaitForAction\n    onFailure: Abort\n"),
        finding: None,
    });
    rows
}

/// One emulator: imagebuilder and Amazon S3 on a single shared engine behind the production
/// router — what `build_router` assembles, narrowed to the two services under test.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// Status and parsed body of one imagebuilder call, with the error shape the header names
/// folded into the body as `$.__type` when the body carries none.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("imagebuilder.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{REGION}/imagebuilder/\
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
    let request = builder.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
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

/// The error shape a refusal names, without its namespace or locator.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// One path-style request to the emulator's Amazon S3 front door: the bucket and the key live
/// in the URI and the body is the object's own bytes.
async fn s3(router: &MultiServiceRouter, path: &str, body: &[u8]) -> u16 {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("https://s3.{REGION}.amazonaws.com{path}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", S3_AUTHORIZATION)
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("the request builds");
    router.dispatch(request).await.status().as_u16()
}

/// `PUT /<bucket>` — `CreateBucket` — so a staged document has a bucket to live in.
async fn given_bucket(router: &MultiServiceRouter) {
    let status = s3(router, &format!("/{BUCKET}"), &[]).await;
    assert_eq!(
        status, 200,
        "setup: expected the document bucket to be created, got {status}"
    );
}

/// `PUT /<bucket>/<key>` — `PutObject` — storing `document` as the object's own body.
async fn given_object(router: &MultiServiceRouter, key: &str, document: &str) {
    let status = s3(router, &format!("/{BUCKET}/{key}"), document.as_bytes()).await;
    assert_eq!(
        status, 200,
        "setup: expected the document {key:?} to be stored, got {status}"
    );
}

/// The build-version ARN the create of `name` at `1.0.0` would mint, as a BUILD workflow.
fn workflow_arn(name: &str) -> String {
    format!("arn:aws:imagebuilder:{REGION}:{ACCOUNT}:workflow/build/{name}/1.0.0/1")
}

/// `GetWorkflow` for one build version.
async fn get_workflow(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/GetWorkflow?workflowBuildVersionArn={arn}"),
        None,
    )
    .await
}

#[tokio::test]
async fn a_workflow_documents_steps_are_validated_before_any_build_version_is_minted() {
    let router = emulator();
    given_bucket(&router).await;

    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("step-rules-{index}");
        let mut body = json!({
            "name": name,
            "semanticVersion": "1.0.0",
            "type": "BUILD",
            "clientToken": format!("srtok-{index}"),
        });
        match row.carrier {
            Carrier::Data => {
                body["data"] = json!(row.document);
            }
            Carrier::Uri => {
                let key = format!("{name}.yaml");
                given_object(&router, &key, &row.document).await;
                body["uri"] = json!(format!("s3://{BUCKET}/{key}"));
            }
        }

        let (status, answered) = call(&router, "PUT", "/CreateWorkflow", Some(&body)).await;
        let arn = workflow_arn(&name);

        let Some(finding) = row.finding.as_deref() else {
            assert_eq!(
                status, 200,
                "case {:?}: expected the create to be accepted, got {status} with {answered}",
                row.case
            );
            let minted = answered
                .get("workflowBuildVersionArn")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_eq!(
                minted, arn,
                "case {:?}: expected the create to mint {arn:?}, got {minted:?}",
                row.case
            );
            // Round trip: the stored workflow reports the document it was created from,
            // verbatim — a value at the documented maximum included.
            let (status, read) = get_workflow(&router, &arn).await;
            assert_eq!(
                status, 200,
                "case {:?}: expected the workflow to read back, got {status} with {read}",
                row.case
            );
            let stored = read["workflow"]["data"].as_str().unwrap_or_default();
            assert_eq!(
                stored, row.document,
                "case {:?}: expected the stored document {:?}, got {stored:?}",
                row.case, row.document
            );
            continue;
        };

        assert_eq!(
            status, 400,
            "case {:?}: expected HTTP 400, got {status} with {answered}",
            row.case
        );
        let code = error_code(&answered);
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {:?}: expected {INVALID_PARAMETER_VALUE:?}, got {code:?}",
            row.case
        );
        let expected = expected_message(row.carrier.member(), finding);
        let message = answered
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {:?}: expected the message {expected:?}, got {message:?}",
            row.case
        );

        // Nothing is minted for a refused document: the build version it would have carried
        // names no workflow this service holds.
        let (status, missing) = get_workflow(&router, &arn).await;
        assert_eq!(
            status, 404,
            "case {:?}: a refused create must mint nothing, got {status} with {missing}",
            row.case
        );
        let code = error_code(&missing);
        assert_eq!(
            code, RESOURCE_NOT_FOUND,
            "case {:?}: expected {RESOURCE_NOT_FOUND:?} for the would-be version, got {code:?}",
            row.case
        );

        // And it is not listed either: the version the create named carries no build.
        let (status, listed) = call(
            &router,
            "POST",
            "/ListWorkflowBuildVersions",
            Some(&json!({
                "workflowVersionArn": format!(
                    "arn:aws:imagebuilder:{REGION}:{ACCOUNT}:workflow/build/{name}/1.0.0"
                ),
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the listing to answer, got {status} with {listed}",
            row.case
        );
        let entries = listed["workflowSummaryList"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            entries.is_empty(),
            "case {:?}: a refused create must leave no build version listed, got {entries:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_document_a_dry_run_refuses_reports_the_steps_finding_rather_than_the_dry_run() {
    let router = emulator();

    // `dryRun` "returns a DryRunOperationException error response" for a request that would
    // have succeeded, so a request whose document is refused reports THAT refusal: the dry run
    // reports the outcome the real create would have had.
    for (case, document, expected) in [
        (
            "a document whose step carries a failure mode no documentation names",
            one_step("    action: WaitForAction\n    onFailure: Shrug\n"),
            (
                400,
                INVALID_PARAMETER_VALUE,
                expected_message(
                    "data",
                    "data.steps[0].onFailure must be one of ['Abort', 'Continue']",
                ),
            ),
        ),
        (
            "a document whose steps are admitted",
            one_step("    action: WaitForAction\n    onFailure: Abort\n"),
            (
                412,
                "DryRunOperationException",
                "Request would have succeeded, but dryRun flag is set.".to_string(),
            ),
        ),
    ] {
        let (status, answered) = call(
            &router,
            "PUT",
            "/CreateWorkflow",
            Some(&json!({
                "name": "step-rules-dry-run",
                "semanticVersion": "1.0.0",
                "type": "BUILD",
                "clientToken": "srtok-dry-run",
                "dryRun": true,
                "data": document,
            })),
        )
        .await;
        let (expected_status, expected_code, expected_message) = expected;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with {answered}"
        );
        let code = error_code(&answered);
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected {expected_code:?}, got {code:?}"
        );
        let message = answered
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected_message,
            "case {case:?}: expected the message {expected_message:?}, got {message:?}"
        );
    }
}
