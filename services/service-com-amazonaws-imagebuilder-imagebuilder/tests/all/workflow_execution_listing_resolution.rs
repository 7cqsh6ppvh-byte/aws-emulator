// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how `ListWorkflowExecutions` resolves the image build version a
//! request names, and what it then answers.
//!
//! The rules under test:
//!
//! * WHICH build version the request addressed is decided by the ARN: an Image Builder image
//!   ARN carries the owner that holds the image and the Region it lives in
//!   (`smithy_query(query="shape",shape="ImageBuildVersionArn")`: pattern
//!   `^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws(?:-[a-z-]+)?):image/[a-z0-9-_]+/[0-9]+\.[0-9]+\.[0-9]+/[0-9]+$`,
//!   whose owner field is either a twelve-digit account or the catalog owner form), and an
//!   endpoint serves one Region: the account this emulator serves, and the catalog AWS
//!   publishes in that Region, whose images this crate's own image reads answer. So an ARN
//!   naming another Region, or another ACCOUNT, addresses an image no call here can reach, and
//!   is reported as the missing required resource it names: HTTP 404 `ResourceNotFoundException`
//!   (`smithy_query(query="shape",shape="ResourceNotFoundException")`, `@httpError` 404, "At
//!   least one of the resources referenced by your request does not exist"), carrying this
//!   service's missing-resource sentence with the resource kind the ARN identifies and the ARN
//!   the request sent.
//! * An ARN that DOES address this endpoint names an image of it, and the answer is the
//!   listing of the runs recorded for that ARN: `workflowExecutions` is "an array of runtime
//!   details that represents each time a workflow ran for the requested image build version.
//!   Image Builder retains workflow execution records for a limited time, so this array can be
//!   empty", and `imageBuildVersionArn` is "the resource Amazon Resource Name (ARN) of the
//!   image build version for which you requested a list of workflow runtime details". So a
//!   build version nothing has recorded a run for is answered HTTP 200 with an empty array and
//!   the ARN echoed back unchanged, never a refusal.
//! * A `nextToken` names a position IN that listing, so a token this listing cannot place has
//!   nothing after it: the page it continues is empty, which is an answer of the listing and
//!   not a refusal of the parameter.
//! * The page size this listing serves is the range its own model states
//!   (`maxResults` targets `RestrictedInteger`, `@range(min: 1, max: 100)`), which is wider
//!   than the ceiling the other listings of this service enforce, so a page size between the
//!   two is served rather than refused (`tests/all/listing_page_size.rs` owns the ceiling of
//!   each listing).
//!
//! The rows span what each rule generalises over: which field of the ARN addresses another
//! endpoint (the Region, the account, both at once) and which owner form this endpoint does
//! serve (its own account, the published catalog), which part of an addressed ARN names nothing
//! (the name, the version, the build node), the page size the request asks for (none, the
//! smallest, each ceiling and one between them), whether a continuation token is sent at all
//! and whether this listing can place it, and whether the build version addressed has recorded
//! runs.
//!
//! Every case drives the real wire path: the production `MultiServiceRouter`, restJson1
//! serialization, this service's front door and the handler behind it, so what is asserted is
//! what a signed AWS SDK request observes.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call is signed for.
const REGION: &str = "us-west-2";

/// A Region no call of this suite is signed for, which a case addresses a build version in.
const OTHER_REGION: &str = "us-east-1";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN of this account
/// carries.
const ACCOUNT: &str = "000000000000";

/// An account that is not this emulator's, which a case addresses a build version in. Twelve
/// digits, as the ARN pattern's account field requires.
const OTHER_ACCOUNT: &str = "210987654321";

/// The owner field Amazon's own published resources carry, which the ARN pattern admits beside
/// a twelve-digit account (`aws(?:-[a-z-]+)?`). The published catalog is served by the endpoint
/// of its own Region, so such an ARN addresses THIS endpoint when its Region is the called one.
const AMAZON_OWNER: &str = "aws";

/// The error a resource the request named that does not exist is reported as
/// (`smithy_query(query="shape",shape="ResourceNotFoundException")`, `@httpError` 404).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The largest page size the listings held to this API's enforced ceiling admit
/// (`crate::state::MAX_LIST_PAGE_SIZE`).
const ENFORCED_CEILING: i64 =
    service_com_amazonaws_imagebuilder_imagebuilder::state::MAX_LIST_PAGE_SIZE as i64;

/// The largest page size THIS listing serves: the maximum its own model states
/// (`crate::state::MAX_WORKFLOW_EXECUTION_PAGE_SIZE`).
const MODELLED_CEILING: i64 =
    service_com_amazonaws_imagebuilder_imagebuilder::state::MAX_WORKFLOW_EXECUTION_PAGE_SIZE as i64;

/// A component document with one build phase, which is all a recipe these cases build needs.
const BUILD_DOCUMENT: &str = concat!(
    "name: HelloWorld\n",
    "schemaVersion: 1.0\n",
    "phases:\n",
    "  - name: build\n",
    "    steps:\n",
    "      - name: Greet\n",
    "        action: ExecuteBash\n",
    "        inputs:\n",
    "          commands:\n",
    "            - echo hello\n",
);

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

/// Status and parsed body of one call, signed for [`REGION`]. The error shape an answer names
/// is folded into the body under `__type`, where `restJson1` also carries it.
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

/// Assert the call succeeded and answer its body.
fn assert_ok(case: &str, status: u16, body: Value) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    body
}

/// Read `name` out of an answer, panicking with the case when it is absent.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// The error shape an answer names, reduced to its shape name.
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence an answer carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One page of `ListWorkflowExecutions` for the build `arn`, with `paging` added to the
/// request.
async fn list_executions(
    router: &MultiServiceRouter,
    arn: &str,
    paging: &[(&str, Value)],
) -> (u16, Value) {
    let mut body = Map::new();
    body.insert("imageBuildVersionArn".to_string(), json!(arn));
    for (member, value) in paging {
        body.insert((*member).to_string(), value.clone());
    }
    call(
        router,
        "POST",
        "/ListWorkflowExecutions",
        Some(&Value::Object(body)),
    )
    .await
}

/// The runtime instances one listed page carries.
fn listed_executions(case: &str, page: &Value) -> Vec<Value> {
    page.get("workflowExecutions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a workflowExecutions array in {page}"))
        .clone()
}

/// An image build version ARN of `account` in `region`, naming the build `build` of version
/// `version` of the image `name`.
fn build_version_arn(region: &str, account: &str, name: &str, version: &str, build: u32) -> String {
    format!("arn:aws:imagebuilder:{region}:{account}:image/{name}/{version}/{build}")
}

/// Queue one build of a recipe this suite creates, answering the image build version ARN it
/// filed. The whole chain a build needs — a component, a recipe over it and an infrastructure
/// configuration — is created through the wire, so the ARN is one this service really holds.
async fn queue_a_build(router: &MultiServiceRouter, name: &str) -> String {
    let case = format!("queue the build {name}");
    let (status, answer) = call(
        router,
        "PUT",
        "/CreateComponent",
        Some(&json!({
            "name": format!("{name}-component"),
            "semanticVersion": "1.0.0",
            "platform": "Linux",
            "clientToken": format!("{name}-component"),
            "data": BUILD_DOCUMENT,
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    let component = text(&case, &answer, "componentBuildVersionArn");

    let (status, answer) = call(
        router,
        "PUT",
        "/CreateImageRecipe",
        Some(&json!({
            "name": format!("{name}-recipe"),
            "semanticVersion": "1.0.0",
            "parentImage": "ami-0123456789abcdef0",
            "clientToken": format!("{name}-recipe"),
            "components": [{ "componentArn": component }],
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    let recipe = text(&case, &answer, "imageRecipeArn");

    let (status, answer) = call(
        router,
        "PUT",
        "/CreateInfrastructureConfiguration",
        Some(&json!({
            "name": format!("{name}-infra"),
            "clientToken": format!("{name}-infra"),
            "instanceProfileName": "EC2InstanceProfileForImageBuilder",
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    let configuration = text(&case, &answer, "infrastructureConfigurationArn");

    let (status, answer) = call(
        router,
        "PUT",
        "/CreateImage",
        Some(&json!({
            "imageRecipeArn": recipe,
            "infrastructureConfigurationArn": configuration,
            "clientToken": format!("{name}-image"),
        })),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageBuildVersionArn")
}

/// RULE: an `imageBuildVersionArn` that addresses another Region, or another account, names an
/// image no call to this endpoint can reach, and is reported as the missing required resource
/// it names.
///
/// The rows differ along WHICH field of the ARN points elsewhere — the Region, the account,
/// the published catalog of another Region, and both fields at once — and along whether the
/// request also carries paging members, which cannot change which resource the ARN addresses.
#[tokio::test]
async fn an_arn_addressing_another_endpoint_reports_the_image_missing() {
    let router = emulator();
    // A build version this endpoint really holds, so the rows below differ from a reachable
    // ARN only in the fields that address an endpoint.
    let held = queue_a_build(&router, "addressed").await;

    // (case, the ARN the request names)
    let rows: Vec<(&str, String)> = vec![
        (
            "a build version of another Region",
            build_version_arn(OTHER_REGION, ACCOUNT, "elsewhere", "1.0.0", 1),
        ),
        (
            "the held build version, re-aimed at another Region",
            held.replace(REGION, OTHER_REGION),
        ),
        (
            "a build version of another account",
            build_version_arn(REGION, OTHER_ACCOUNT, "elsewhere", "1.0.0", 1),
        ),
        (
            "the held build version, re-aimed at another account",
            held.replace(ACCOUNT, OTHER_ACCOUNT),
        ),
        (
            "a build version of Amazon's catalog in another Region",
            build_version_arn(OTHER_REGION, AMAZON_OWNER, "amazon-linux-2", "2024.1.1", 1),
        ),
        (
            "a build version of another account in another Region",
            build_version_arn(OTHER_REGION, OTHER_ACCOUNT, "elsewhere", "9.9.9", 7),
        ),
    ];
    for (case, arn) in rows {
        for paging in [
            Vec::new(),
            vec![("maxResults", json!(1))],
            vec![("nextToken", json!("a-token-this-store-never-issued"))],
        ] {
            let case = format!("{case} with paging {paging:?}");
            let (status, refused) = list_executions(&router, &arn, &paging).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404 for {arn}, got {status} with {refused}"
            );
            let code = error_code(&case, &refused);
            assert_eq!(
                code, RESOURCE_NOT_FOUND,
                "case {case:?}: expected the error code {RESOURCE_NOT_FOUND:?}, got {code:?}"
            );
            // The sentence names the resource kind the ARN identifies and the ARN the request
            // sent, which is this service's one missing-resource statement.
            let expected =
                format!("The following required resource 'Image' cannot be found: '{arn}'.");
            let actual = error_message(&refused);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}

/// RULE: an `imageBuildVersionArn` that addresses this endpoint names an image of it, and the
/// answer is the runs recorded for that ARN — an empty array, the ARN echoed back and a request
/// id when none is recorded, rather than a refusal.
///
/// The rows differ along which part of the addressed ARN names nothing (the image name, the
/// version nodes, the build node), along the owner form this endpoint serves (its own account,
/// and the catalog AWS publishes in this Region, which no build of this account ran a workflow
/// for), and along the page size the request asks for, including the ceiling the other listings
/// of this service enforce, the one past it this listing serves, and the maximum its own model
/// states.
#[tokio::test]
async fn an_addressed_build_version_with_no_recorded_run_lists_none() {
    let router = emulator();
    // One build version this endpoint holds, so the store is not empty: what makes the rows
    // below empty is that no run is recorded for the ARN they name.
    let held = queue_a_build(&router, "unrecorded").await;

    // (case, the ARN the request names)
    let rows: Vec<(&str, String)> = vec![
        (
            "an image name nothing created",
            build_version_arn(REGION, ACCOUNT, "never-built", "1.0.0", 1),
        ),
        (
            "a version of the held image that nothing built",
            held.replace("/1.0.0/", "/9.9.9/"),
        ),
        (
            "a build node of the held version that nothing built",
            format!("{}/4", held.trim_end_matches("/1")),
        ),
        (
            "an image name of the longest admitted form",
            build_version_arn(REGION, ACCOUNT, "a_b-c0123456789", "12.34.56", 78),
        ),
        (
            "a build version of Amazon's catalog in this Region",
            build_version_arn(REGION, AMAZON_OWNER, "amazon-linux-2", "2024.1.1", 1),
        ),
        (
            "another catalog owner form of this Region",
            build_version_arn(REGION, "aws-marketplace", "published", "1.0.0", 1),
        ),
    ];
    for (case, arn) in rows {
        for page_size in [
            None,
            Some(1),
            Some(ENFORCED_CEILING),
            Some(ENFORCED_CEILING + 1),
            Some(MODELLED_CEILING),
        ] {
            let case = format!("{case} at maxResults={page_size:?}");
            let paging: Vec<(&str, Value)> = page_size
                .map(|size| vec![("maxResults", json!(size))])
                .unwrap_or_default();
            let (status, page) = list_executions(&router, &arn, &paging).await;
            let page = assert_ok(&case, status, page);
            let entries = listed_executions(&case, &page);
            assert!(
                entries.is_empty(),
                "case {case:?}: expected no runtime instance, got {entries:?}"
            );
            assert_eq!(
                page.get("imageBuildVersionArn").and_then(Value::as_str),
                Some(arn.as_str()),
                "case {case:?}: expected the build version the request named echoed, got {page}"
            );
            assert!(
                page.get("requestId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty()),
                "case {case:?}: expected a request id, got {page}"
            );
            assert!(
                page.get("nextToken").is_none_or(Value::is_null),
                "case {case:?}: an empty page continues nothing, got {page}"
            );
        }
    }
}

/// RULE: a `nextToken` names a position in the listing it was issued for, so one this listing
/// can place continues the walk and one it cannot has nothing after it — an empty page, not a
/// refusal.
///
/// The rows differ along why the token cannot be placed: no token of this service at all, a
/// token of this service's form that was never issued, and a token this listing DID issue with
/// one character changed.
#[tokio::test]
async fn a_token_this_listing_cannot_place_continues_an_empty_page() {
    let router = emulator();
    let recorded = queue_a_build(&router, "placed").await;

    // The build recorded one run per workflow it was configured with, so the listing is not
    // empty and a page of one truncates it.
    let case = "the first page of one";
    let (status, first) = list_executions(&router, &recorded, &[("maxResults", json!(1))]).await;
    let first = assert_ok(case, status, first);
    let entries = listed_executions(case, &first);
    assert_eq!(
        entries.len(),
        1,
        "case {case:?}: expected exactly one entry, got {first}"
    );
    let issued = text(case, &first, "nextToken");

    // The token this listing issued continues the walk, so the second page carries the run the
    // first did not.
    let case = "the page the issued token continues";
    let (status, second) = list_executions(
        &router,
        &recorded,
        &[("maxResults", json!(1)), ("nextToken", json!(issued))],
    )
    .await;
    let second = assert_ok(case, status, second);
    let continued = listed_executions(case, &second);
    assert_eq!(
        continued.len(),
        1,
        "case {case:?}: expected exactly one entry, got {second}"
    );
    assert_ne!(
        continued.first().and_then(|entry| entry.get("workflowExecutionId")),
        entries.first().and_then(|entry| entry.get("workflowExecutionId")),
        "case {case:?}: expected the run the first page did not carry, got {second}"
    );

    // (case, the token the request hands back)
    let edited = {
        let mut edited = issued.clone();
        let last = edited.pop().unwrap_or('A');
        edited.push(if last == 'A' { 'B' } else { 'A' });
        edited
    };
    let rows: Vec<(&str, String)> = vec![
        (
            "a token of no form this service issues",
            "not-a-token-this-store-issued".to_string(),
        ),
        (
            "a token of this service's form that was never issued",
            "QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVowMTIzNDU2Nzg5".to_string(),
        ),
        ("a token issued for this listing, edited", edited),
    ];
    for (case, token) in rows {
        let (status, page) = list_executions(&router, &recorded, &[("nextToken", json!(token))]).await;
        let page = assert_ok(case, status, page);
        let entries = listed_executions(case, &page);
        assert!(
            entries.is_empty(),
            "case {case:?}: expected nothing after a position this listing cannot place, got \
             {entries:?}"
        );
        assert_eq!(
            page.get("imageBuildVersionArn").and_then(Value::as_str),
            Some(recorded.as_str()),
            "case {case:?}: expected the build version the request named echoed, got {page}"
        );
    }
}

/// RULE: the listing of a build version this endpoint holds reports the runs that build
/// recorded, so an addressed ARN with runs and one without differ only in what the store holds
/// for them — the 200 is computed from state and not fixed.
#[tokio::test]
async fn an_addressed_build_version_lists_the_runs_the_build_recorded() {
    let router = emulator();
    let recorded = queue_a_build(&router, "listed").await;

    let case = "the build this endpoint holds";
    let (status, page) = list_executions(&router, &recorded, &[]).await;
    let page = assert_ok(case, status, page);
    let entries = listed_executions(case, &page);
    assert!(
        !entries.is_empty(),
        "case {case:?}: expected the runs the build recorded, got {page}"
    );
    for entry in &entries {
        let id = entry
            .get("workflowExecutionId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            id.starts_with("wf-"),
            "case {case:?}: expected a runtime instance id, got {entry}"
        );
        // Every listed run is a run of the build the request named, which a read of it reports
        // for itself.
        let read_case = format!("the read of {id}");
        let (status, read) = call(
            &router,
            "GET",
            &format!("/GetWorkflowExecution?workflowExecutionId={id}"),
            None,
        )
        .await;
        let read = assert_ok(&read_case, status, read);
        assert_eq!(
            read.get("imageBuildVersionArn").and_then(Value::as_str),
            Some(recorded.as_str()),
            "case {read_case:?}: expected the build that ran it, got {read}"
        );
    }
    assert_eq!(
        page.get("imageBuildVersionArn").and_then(Value::as_str),
        Some(recorded.as_str()),
        "case {case:?}: expected the build version the request named echoed, got {page}"
    );
}
