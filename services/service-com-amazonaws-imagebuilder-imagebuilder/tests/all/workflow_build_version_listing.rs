// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListWorkflowBuildVersions`: which build versions one reference
//! reaches, and how the listing pages.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handlers — so what is asserted is what a
//! signed AWS SDK request observes. The build versions listed are the ones `CreateWorkflow`
//! minted, and each entry is checked against what `GetWorkflow` reports for that same build.
//!
//! The rules under test:
//!
//! * the listing reports the build versions of the workflow its `workflowVersionArn` names,
//!   read as every versioned reference of this service is: "The version segments can contain
//!   wildcards (x) to match multiple versions of the workflow. If you don't specify an ARN,
//!   the response lists build versions for all of the workflows in your account" (the
//!   member's own documentation), with the STAGE part of the reference, so one name's build
//!   and test workflows are different resources;
//! * each entry is the modelled `WorkflowSummary` of one build —
//!   `smithy_query(query="shape",shape="WorkflowSummary")` — carrying that build's own ARN,
//!   build number included, and the metadata a read of it reports;
//! * a page carries at most `maxResults` entries and answers a `nextToken` only while an
//!   entry it did not carry remains; a token this listing did not issue for THIS query is
//!   refused as that parameter's value.
//!
//! The rows span what the rules generalise over: the form of the reference (an exact version,
//! a patch wildcard, a minor wildcard, every version, no reference at all), the stage it
//! names, a name nothing created, a Region nothing was created in, and how many build
//! versions one name+version pair holds.

//! The harness here — the mounted emulator, the signed call, the create and the one-page read
//! — is this operation's own, and is shared with the sibling suite
//! `workflow_build_version_listing_tracks_the_store`, which drives the same listing across
//! creates and deletes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
pub(crate) const REGION: &str = "us-east-1";

/// A Region nothing here creates a workflow in.
const OTHER_REGION: &str = "us-west-2";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
pub(crate) const ACCOUNT: &str = "000000000000";

/// The error a value this service cannot accept for a parameter is refused with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The requirement a page token this listing did not issue is refused with.
const TOKEN_REQUIREMENT: &str = "The provided token does not meet the required format.";

/// A workflow document whose single step is one this service accepts.
pub(crate) fn document(step: &str) -> String {
    format!(
        "name: Listing\nschemaVersion: 1.0\nsteps:\n  - name: {step}\n    \
         action: LaunchInstance\n    onFailure: Abort\n"
    )
}

/// One emulator, mounted exactly as the router mounts it.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
}

/// Status and parsed body of one call, signed for `region`, with the error shape the header
/// names folded into the body as `$.__type` when the body carries none.
pub(crate) async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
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

/// Status and parsed body of one call signed for [`REGION`].
pub(crate) async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    call_in(router, REGION, method, uri, body).await
}

/// The error shape a refusal names, without its namespace or locator.
pub(crate) fn error_code(body: &Value) -> String {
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

/// The version ARN of one stage, name and version pattern in `region` — what the listing's
/// `workflowVersionArn` carries.
pub(crate) fn version_arn(region: &str, stage: &str, name: &str, version: &str) -> String {
    format!("arn:aws:imagebuilder:{region}:{ACCOUNT}:workflow/{stage}/{name}/{version}")
}

/// The build version ARN of one build of a stage, name and version in [`REGION`].
fn build_arn(stage: &str, name: &str, version: &str, build: u64) -> String {
    format!("{}/{build}", version_arn(REGION, stage, name, version))
}

/// `CreateWorkflow` for one build version, answering the ARN it minted.
pub(crate) async fn given_workflow(
    router: &MultiServiceRouter,
    name: &str,
    workflow_type: &str,
    version: &str,
    step: &str,
    token: &str,
) -> String {
    let (status, created) = call(
        router,
        "PUT",
        "/CreateWorkflow",
        Some(&json!({
            "name": name,
            "semanticVersion": version,
            "type": workflow_type,
            "clientToken": token,
            "description": format!("the {step} build of {name}"),
            "changeDescription": format!("step {step}"),
            "tags": { "suite": "build-version-listing" },
            "data": document(step),
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected the create of {name:?} {version:?} to be accepted, got {status} with \
         {created}"
    );
    created
        .get("workflowBuildVersionArn")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One page of the listing: the ARNs it carried, in the order it carried them, and the token
/// it answered.
pub(crate) async fn listed(
    router: &MultiServiceRouter,
    body: &Value,
) -> (u16, Value, Vec<String>, Option<String>) {
    let (status, answered) = call(router, "POST", "/ListWorkflowBuildVersions", Some(body)).await;
    let arns = answered
        .get("workflowSummaryList")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry
                        .get("arn")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    let token = answered
        .get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string);
    (status, answered, arns, token)
}

/// Stage the store: one name with two builds of `1.0.0` and one of `1.1.0`, the same name as
/// a TEST workflow, and a second name.
async fn stage(router: &MultiServiceRouter) {
    given_workflow(router, "listing-alpha", "BUILD", "1.0.0", "first", "lbvt-1").await;
    given_workflow(router, "listing-alpha", "BUILD", "1.0.0", "second", "lbvt-2").await;
    given_workflow(router, "listing-alpha", "BUILD", "1.1.0", "third", "lbvt-3").await;
    given_workflow(router, "listing-alpha", "TEST", "1.0.0", "fourth", "lbvt-4").await;
    given_workflow(router, "listing-beta", "BUILD", "2.0.0", "fifth", "lbvt-5").await;
}

#[tokio::test]
async fn a_reference_reaches_the_build_versions_the_store_holds_for_it() {
    let router = emulator();
    stage(&router).await;

    let alpha_1_0_0_1 = build_arn("build", "listing-alpha", "1.0.0", 1);
    let alpha_1_0_0_2 = build_arn("build", "listing-alpha", "1.0.0", 2);
    let alpha_1_1_0_1 = build_arn("build", "listing-alpha", "1.1.0", 1);
    let alpha_test = build_arn("test", "listing-alpha", "1.0.0", 1);
    let beta = build_arn("build", "listing-beta", "2.0.0", 1);

    // (case, the reference, the build version ARNs the listing must report in order)
    let rows: Vec<(&str, Option<String>, Vec<&String>)> = vec![
        (
            "an exact version, which two builds carry",
            Some(version_arn(REGION, "build", "listing-alpha", "1.0.0")),
            vec![&alpha_1_0_0_1, &alpha_1_0_0_2],
        ),
        (
            "a patch wildcard",
            Some(version_arn(REGION, "build", "listing-alpha", "1.0.x")),
            vec![&alpha_1_0_0_1, &alpha_1_0_0_2],
        ),
        (
            "a minor wildcard, which reaches another version too",
            Some(version_arn(REGION, "build", "listing-alpha", "1.x.x")),
            vec![&alpha_1_0_0_1, &alpha_1_0_0_2, &alpha_1_1_0_1],
        ),
        (
            "every version of one name",
            Some(version_arn(REGION, "build", "listing-alpha", "x.x.x")),
            vec![&alpha_1_0_0_1, &alpha_1_0_0_2, &alpha_1_1_0_1],
        ),
        (
            "the TEST stage of that same name, which is another resource",
            Some(version_arn(REGION, "test", "listing-alpha", "x.x.x")),
            vec![&alpha_test],
        ),
        (
            "no reference at all, which lists every workflow of the Region",
            None,
            vec![
                &alpha_1_0_0_1,
                &alpha_1_0_0_2,
                &alpha_1_1_0_1,
                &beta,
                &alpha_test,
            ],
        ),
        (
            "a name nothing created",
            Some(version_arn(REGION, "build", "listing-gamma", "x.x.x")),
            Vec::new(),
        ),
        (
            "a version of a Region nothing was created in",
            Some(version_arn(OTHER_REGION, "build", "listing-alpha", "x.x.x")),
            Vec::new(),
        ),
    ];

    for (case, reference, expected) in rows {
        let mut body = json!({});
        if let Some(reference) = reference.as_deref() {
            body["workflowVersionArn"] = json!(reference);
        }
        let (status, answered, arns, token) = listed(&router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {answered}"
        );
        let expected: Vec<String> = expected.into_iter().cloned().collect();
        assert_eq!(
            arns, expected,
            "case {case:?}: expected the build versions {expected:?}, got {arns:?}"
        );
        assert_eq!(
            token, None,
            "case {case:?}: a page carrying every entry must answer no token, got {token:?}"
        );
    }
}

#[tokio::test]
async fn every_entry_reports_what_a_read_of_that_build_reports() {
    let router = emulator();
    stage(&router).await;

    let (status, answered, arns, _) = listed(
        &router,
        &json!({
            "workflowVersionArn": version_arn(REGION, "build", "listing-alpha", "x.x.x"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected HTTP 200, got {status} with {answered}"
    );
    let entries = answered["workflowSummaryList"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    // Each entry is read against `GetWorkflow` for the SAME build version: the listing is a
    // report of the store, not a second account of it.
    for (entry, arn) in entries.iter().zip(arns.iter()) {
        let (status, read) = call(
            &router,
            "GET",
            &format!("/GetWorkflow?workflowBuildVersionArn={arn}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {arn:?}: expected the build version to read back, got {status} with {read}"
        );
        let workflow = &read["workflow"];
        for member in [
            "name",
            "version",
            "description",
            "changeDescription",
            "type",
            "owner",
            "dateCreated",
        ] {
            let listed = entry.get(member).cloned();
            let reported = workflow.get(member).cloned();
            assert_eq!(
                listed, reported,
                "case {arn:?}: expected the entry's {member:?} to be what the read reports \
                 ({reported:?}), got {listed:?}"
            );
        }
        // `tags` is the one member a listed entry states more about than a read of the same
        // build: the tags the read reports, plus this listing's statement of the entry's own
        // identity — its ARN, and the identifier the service assigned it (the rule itself is
        // `workflow_summary_identity_tags.rs`).
        let mut expected = workflow["tags"]
            .as_object()
            .cloned()
            .unwrap_or_else(|| panic!("case {arn:?}: expected the read to report a tag map"));
        expected.insert("resourceArn".to_string(), json!(arn));
        let internal_id = entry
            .pointer("/tags/internalId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {arn:?}: expected the entry to state an internalId, got {entry}")
            });
        assert!(
            !internal_id.is_empty(),
            "case {arn:?}: expected a non-empty internalId, got {internal_id:?}"
        );
        expected.insert("internalId".to_string(), json!(internal_id));
        let listed = entry["tags"].as_object().cloned().unwrap_or_default();
        assert_eq!(
            listed, expected,
            "case {arn:?}: expected the entry's tags to be the read's tags plus the entry's \
             own identity ({expected:?}), got {listed:?}"
        );
    }
}

#[tokio::test]
async fn the_listing_pages_through_the_build_versions_it_reaches() {
    let router = emulator();
    stage(&router).await;

    let reference = version_arn(REGION, "build", "listing-alpha", "x.x.x");
    let expected = vec![
        build_arn("build", "listing-alpha", "1.0.0", 1),
        build_arn("build", "listing-alpha", "1.0.0", 2),
        build_arn("build", "listing-alpha", "1.1.0", 1),
    ];

    // A page of one: each page carries the next entry, and the token stops once the last one
    // has been carried.
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    let mut first_token = None;
    for step in 0..expected.len() {
        let mut body = json!({ "workflowVersionArn": reference, "maxResults": 1 });
        if let Some(token) = token.as_deref() {
            body["nextToken"] = json!(token);
        }
        let (status, answered, arns, next) = listed(&router, &body).await;
        assert_eq!(
            status, 200,
            "case \"page {step}\": expected HTTP 200, got {status} with {answered}"
        );
        assert_eq!(
            arns.len(),
            1,
            "case \"page {step}\": expected one entry, got {arns:?}"
        );
        walked.extend(arns);
        let last_page = step + 1 == expected.len();
        assert_eq!(
            next.is_none(),
            last_page,
            "case \"page {step}\": expected a further token only while entries remain, got \
             {next:?}"
        );
        if step == 0 {
            first_token = next.clone();
        }
        token = next;
    }
    assert_eq!(
        walked, expected,
        "case \"the whole listing, one entry at a time\": expected {expected:?}, got {walked:?}"
    );

    // A token this listing issued for ANOTHER query is not a position in this one, and
    // neither is a value this service never issued.
    let issued = first_token.expect("the first page's token");
    for (case, token) in [
        ("a token issued for another reference", issued.as_str()),
        ("a value this service never issued", "not-a-token"),
    ] {
        let (status, refused, _, _) = listed(
            &router,
            &json!({
                "workflowVersionArn": version_arn(REGION, "build", "listing-beta", "x.x.x"),
                "nextToken": token,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {refused}"
        );
        let code = error_code(&refused);
        assert_eq!(
            code, INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {INVALID_PARAMETER_VALUE:?}, got {code:?}"
        );
        let expected = format!(
            "The value supplied for parameter 'nextToken' is not valid. {TOKEN_REQUIREMENT}"
        );
        let message = refused
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?}"
        );
    }
}
