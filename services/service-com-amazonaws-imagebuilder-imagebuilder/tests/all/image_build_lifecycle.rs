// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the LIFE of an image build: the stages it passes through, what a
//! delete of it may do while it is in one of them, and how a build whose infrastructure cannot
//! be realised ends.
//!
//! Every case drives the real wire path (the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers), so what is asserted is what
//! a signed AWS SDK request observes. The emulator's own Amazon EC2 is mounted beside
//! imagebuilder on one engine, exactly the way the assembled emulator runs them, because the
//! network a build is told to build on — and the AMI it produces — are EC2's resources: every
//! security group and subnet a case names is one EC2 itself answers for.
//!
//! The rules under test:
//!
//! * `ImageState`'s `status` is "the status of the image. A new image moves through build,
//!   test, and distribution statuses during creation, and ends in the `AVAILABLE`, `FAILED`,
//!   or `CANCELLED` state" (`smithy_query(query="shape",shape="ImageState")`). So a build a
//!   call queued is IN FLIGHT: it reports one of the statuses that are not an end state, in
//!   the order the modelled `ImageStatus` enum declares them, until it has run every stage —
//!   and the test stage is one a build runs only when `imageTestsEnabled` says tests "run
//!   after building the image".
//! * `DeleteImage` "fails while the image build is still running. Cancel an in-progress build
//!   with `CancelImageCreation` before you delete the image"
//!   (`smithy_query(query="doc",shape="DeleteImage")`), with the modelled
//!   `ResourceDependencyException` (a client error, `@httpError` 400). So the delete of a
//!   build that has not ended is refused and removes nothing, the delete of one that has
//!   ended removes it, and a read of what was removed reports it missing.
//! * `DeleteImagePipeline` "can delete a pipeline while a build that it started is still
//!   running. The build continues independently", so the build outlives its pipeline.
//! * An infrastructure configuration's `securityGroupIds` are "the security group IDs to
//!   associate with the instance used to customize your Amazon EC2 AMI" and its `subnetId`
//!   "the subnet ID in which to place" it: both are Amazon EC2's resources, resolved when the
//!   build launches that instance rather than when the configuration is stored. A build told
//!   to use a network EC2 does not hold cannot launch its instance, so it ends `FAILED`,
//!   reporting the reason EC2 gave and — `ImageState`'s `failureContext` being set "only when
//!   the image status is FAILED" — the stage it failed in; it produces no AMI, and the
//!   pipeline that started it reports that status as its `lastRunStatus`. A build over a
//!   network EC2 holds ends `AVAILABLE` with the AMI it produced.
//!
//! The rows span what the rules generalise over: which path queued the build (a build asked
//! for by hand, a pipeline execution), whether the build runs its tests, which part of the
//! network the configuration names is absent (a security group, a subnet), and a
//! configuration that names a network EC2 holds or names none at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every case signs for; the ARNs it creates carry it.
const REGION: &str = "us-west-2";

/// A build component document: one `build` phase, which is all a recipe these cases
/// reference needs in order to report a platform.
const BUILD_DOCUMENT: &str = "name: HelloWorld\nschemaVersion: 1.0\nphases:\n  - name: build\n    steps:\n      - name: Greet\n        action: ExecuteBash\n        inputs:\n          commands:\n            - echo hello\n";

/// The statuses a build reports while it is still running: the values of the modelled
/// `ImageStatus` enum that are not one of the three end states its own documentation names
/// ("ends in the `AVAILABLE`, `FAILED`, or `CANCELLED` state"), in the order the enum declares
/// them (`smithy_query(query="shape",shape="ImageStatus")`).
const IN_FLIGHT_STATUSES: &[&str] = &[
    "PENDING",
    "CREATING",
    "BUILDING",
    "TESTING",
    "DISTRIBUTING",
    "INTEGRATING",
];

/// The stage a build runs its tests in, which a build whose tests are switched off never
/// reports.
const TEST_STATUS: &str = "TESTING";

/// The end state of a build that produced its image.
const AVAILABLE_STATUS: &str = "AVAILABLE";

/// The end state of a build whose work could not be done.
const FAILED_STATUS: &str = "FAILED";

/// The end state of a build something stopped.
const CANCELLED_STATUS: &str = "CANCELLED";

/// The three statuses a build ENDS in, which is what a case polling for a terminal status
/// waits for.
const END_STATUSES: &[&str] = &[AVAILABLE_STATUS, FAILED_STATUS, CANCELLED_STATUS];

/// The error a delete of a build that is still running earns
/// (`smithy_query(query="operation",operation="DeleteImage")`: a client error, `@httpError`
/// 400).
const RESOURCE_DEPENDENCY: &str = "ResourceDependencyException";

/// The error a reference reaching no image of the calling Region earns.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// A security group id no group of the account has: the long-form shape the documentation's
/// own examples use, which no group this emulator's EC2 ever issued carries.
const ABSENT_SECURITY_GROUP: &str = "sg-0123456789abcdef0";

/// A subnet id no subnet of the account has, in the same long-form shape.
const ABSENT_SUBNET: &str = "subnet-0123456789abcdef0";

/// How long a case waits for a condition it polls for before giving up. Generous: a build's
/// own stages take a few seconds each (`crate::state::IMAGE_BUILD_SPAN`), and what a case
/// asserts is the CONDITION it polls for, never how fast the host reached it.
const CONDITION_DEADLINE: Duration = Duration::from_secs(120);

/// How long a case waits between two reads while polling for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One emulator: imagebuilder and Amazon EC2 on a single shared engine behind the production
/// router — what `build_router` assembles, narrowed to the two services under test.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// An EC2 client over the router's own in-process callback: no socket is opened and nothing
/// leaves the process, and the endpoint below is only the address that transport routes on.
fn ec2_client(router: &MultiServiceRouter) -> ::aws_sdk_ec2::Client {
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_ec2::Config::builder()
        .behavior_version(::aws_sdk_ec2::config::BehaviorVersion::latest())
        .region(::aws_sdk_ec2::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://ec2.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_ec2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_ec2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_ec2::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_ec2::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_ec2::Client::from_conf(config)
}

/// One AMI id the account's own image catalog holds, read from EC2 rather than written here:
/// the published images a fresh account already has are the ones it can build from.
async fn held_ami_id(router: &MultiServiceRouter) -> String {
    let answered = ec2_client(router)
        .describe_images()
        .owners("amazon")
        .send()
        .await
        .expect("ec2:DescribeImages answers");
    answered
        .images()
        .iter()
        .filter_map(|image| image.image_id().map(str::to_string))
        .next()
        .expect("the account's own image catalog holds at least one image")
}

/// One security group id the account really has in this Region, read from EC2: the default
/// security group of the account's default VPC.
async fn held_security_group_id(router: &MultiServiceRouter) -> String {
    let answered = ec2_client(router)
        .describe_security_groups()
        .send()
        .await
        .expect("ec2:DescribeSecurityGroups answers");
    answered
        .security_groups()
        .iter()
        .filter_map(|group| group.group_id().map(str::to_string))
        .next()
        .expect("the account's default VPC has a security group")
}

/// One subnet id the account really has in this Region, read from EC2: a default subnet of the
/// account's default VPC.
async fn held_subnet_id(router: &MultiServiceRouter) -> String {
    let answered = ec2_client(router)
        .describe_subnets()
        .send()
        .await
        .expect("ec2:DescribeSubnets answers");
    answered
        .subnets()
        .iter()
        .filter_map(|subnet| subnet.subnet_id().map(str::to_string))
        .next()
        .expect("the account's default VPC has a subnet")
}

/// A request signed for `imagebuilder` in `REGION`: the signal the router routes on and the
/// handlers read the Region from.
fn request(method: &str, uri: &str, body: Option<&Value>) -> http::Request<bytes::Bytes> {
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
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call. An empty body reads as `Value::Null`.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(method, uri, body)).await;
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
    // restJson1 carries the error shape in `__type`, and the framework also sets the
    // `x-amzn-errortype` header; fold the header in so one accessor reads either.
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// Read `name` out of an answer, panicking with the case when it is absent.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// Assert the call succeeded and answer its body.
fn assert_ok(case: &str, status: u16, body: Value) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    body
}

/// The `__type` of an error answer, with any shape-id prefix dropped.
fn error_code(case: &str, body: &Value) -> String {
    let rendered = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a __type member in {body}"));
    rendered
        .rsplit(['#', '/'])
        .next()
        .unwrap_or(rendered)
        .to_string()
}

/// Assert the answer is a refusal carrying `expected` status, `code` and `message`.
fn assert_refused(case: &str, status: u16, body: &Value, expected: u16, code: &str, message: &str) {
    assert_eq!(
        status, expected,
        "case {case:?}: expected HTTP {expected}, got {status} with {body}"
    );
    let actual_code = error_code(case, body);
    assert_eq!(
        actual_code, code,
        "case {case:?}: expected {code:?}, got {actual_code:?} with {body}"
    );
    let actual_message = text(case, body, "message");
    assert_eq!(
        actual_message, message,
        "case {case:?}: expected the message {message:?}, got {actual_message:?}"
    );
}

/// An ARN label as a signed request puts it in a URI query.
fn encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// `CreateComponent` for one build version of `name`, answering its build version ARN.
async fn create_component(router: &MultiServiceRouter, name: &str) -> String {
    let body = json!({
        "name": name,
        "semanticVersion": "1.0.0",
        "platform": "Linux",
        "clientToken": format!("component-{name}"),
        "data": BUILD_DOCUMENT,
    });
    let case = format!("create the component {name}");
    let (status, answer) = call(router, "PUT", "/CreateComponent", Some(&body)).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "componentBuildVersionArn")
}

/// `CreateImageRecipe` for `name` over `parent_image`, answering the recipe's own ARN.
async fn create_recipe(
    router: &MultiServiceRouter,
    name: &str,
    parent_image: &str,
    component_arn: &str,
) -> String {
    let body = json!({
        "name": name,
        "semanticVersion": "1.0.0",
        "parentImage": parent_image,
        "clientToken": format!("recipe-{name}"),
        "components": [{ "componentArn": component_arn }],
    });
    let case = format!("create the image recipe {name}");
    let (status, answer) = call(router, "PUT", "/CreateImageRecipe", Some(&body)).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageRecipeArn")
}

/// `CreateInfrastructureConfiguration` for `name`, naming the security groups and the subnet
/// its builds launch their instance with, answering its ARN.
async fn create_configuration(
    router: &MultiServiceRouter,
    name: &str,
    security_group_ids: &[&str],
    subnet_id: Option<&str>,
) -> String {
    let mut body = json!({
        "name": name,
        "clientToken": format!("configuration-{name}"),
        "instanceProfileName": "EC2InstanceProfileForImageBuilder",
    });
    if !security_group_ids.is_empty() {
        body["securityGroupIds"] = json!(security_group_ids);
    }
    if let Some(subnet_id) = subnet_id {
        body["subnetId"] = json!(subnet_id);
    }
    let case = format!("create the infrastructure configuration {name}");
    let (status, answer) =
        call(router, "PUT", "/CreateInfrastructureConfiguration", Some(&body)).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "infrastructureConfigurationArn")
}

/// `CreateImagePipeline` for `name`, with the test settings its builds run under when the
/// case names them, answering the pipeline's own ARN.
async fn create_pipeline(
    router: &MultiServiceRouter,
    name: &str,
    recipe_arn: &str,
    configuration_arn: &str,
    tests_enabled: Option<bool>,
) -> String {
    let mut body = json!({
        "name": name,
        "clientToken": format!("pipeline-{name}"),
        "imageRecipeArn": recipe_arn,
        "infrastructureConfigurationArn": configuration_arn,
    });
    if let Some(tests_enabled) = tests_enabled {
        body["imageTestsConfiguration"] = json!({ "imageTestsEnabled": tests_enabled });
    }
    let case = format!("create the image pipeline {name}");
    let (status, answer) = call(router, "PUT", "/CreateImagePipeline", Some(&body)).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imagePipelineArn")
}

/// `StartImagePipelineExecution` of `pipeline_arn`, answering the build version ARN it queued.
async fn start_pipeline(router: &MultiServiceRouter, pipeline_arn: &str, token: &str) -> String {
    let body = json!({ "imagePipelineArn": pipeline_arn, "clientToken": token });
    let case = format!("start the pipeline {pipeline_arn}");
    let (status, answer) = call(
        router,
        "PUT",
        "/StartImagePipelineExecution",
        Some(&body),
    )
    .await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageBuildVersionArn")
}

/// `CreateImage` of `recipe_arn` under `configuration_arn`, answering the build version ARN it
/// queued.
async fn create_image(
    router: &MultiServiceRouter,
    recipe_arn: &str,
    configuration_arn: &str,
    token: &str,
) -> String {
    let body = json!({
        "imageRecipeArn": recipe_arn,
        "infrastructureConfigurationArn": configuration_arn,
        "clientToken": token,
    });
    let case = format!("create the image of {recipe_arn}");
    let (status, answer) = call(router, "PUT", "/CreateImage", Some(&body)).await;
    let answer = assert_ok(&case, status, answer);
    text(&case, &answer, "imageBuildVersionArn")
}

/// `GetImage` of `reference`.
async fn get_image(router: &MultiServiceRouter, reference: &str) -> (u16, Value) {
    let uri = format!("/GetImage?imageBuildVersionArn={}", encode(reference));
    call(router, "GET", &uri, None).await
}

/// The `image` of a successful `GetImage` answer.
async fn read_image(router: &MultiServiceRouter, reference: &str) -> Value {
    let case = format!("read the image {reference}");
    let (status, answer) = get_image(router, reference).await;
    let answer = assert_ok(&case, status, answer);
    answer
        .get("image")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an image member in {answer}"))
}

/// `DeleteImage` of `reference`.
async fn delete_image(router: &MultiServiceRouter, reference: &str) -> (u16, Value) {
    let uri = format!("/DeleteImage?imageBuildVersionArn={}", encode(reference));
    call(router, "DELETE", &uri, None).await
}

/// `DeleteImagePipeline` of `reference`.
async fn delete_pipeline(router: &MultiServiceRouter, reference: &str) -> (u16, Value) {
    let uri = format!("/DeleteImagePipeline?imagePipelineArn={}", encode(reference));
    call(router, "DELETE", &uri, None).await
}

/// `CancelImageCreation` of `reference`, with `token`.
async fn cancel_image_creation(
    router: &MultiServiceRouter,
    reference: &str,
    token: &str,
) -> (u16, Value) {
    let body = json!({ "imageBuildVersionArn": reference, "clientToken": token });
    call(router, "PUT", "/CancelImageCreation", Some(&body)).await
}

/// The `lastRunStatus` the pipeline `reference` reports, or `None` while it reports none.
async fn pipeline_last_run_status(router: &MultiServiceRouter, reference: &str) -> Option<String> {
    let case = format!("read the pipeline {reference}");
    let uri = format!("/GetImagePipeline?imagePipelineArn={}", encode(reference));
    let (status, answer) = call(router, "GET", &uri, None).await;
    let answer = assert_ok(&case, status, answer);
    answer
        .get("imagePipeline")
        .and_then(|pipeline| pipeline.get("lastRunStatus"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The `state.status` of an image a read answered.
fn image_status(case: &str, image: &Value) -> String {
    let state = image
        .get("state")
        .unwrap_or_else(|| panic!("case {case:?}: expected a state in {image}"));
    text(case, state, "status")
}

/// The AMIs an image reports as its output resources, or `None` when it reports none of that
/// kind.
fn output_amis(image: &Value) -> Option<Vec<Value>> {
    image
        .get("outputResources")
        .and_then(|resources| resources.get("amis"))
        .and_then(Value::as_array)
        .cloned()
}

/// Read `reference` until it reports a status a build ENDS in, and answer the image it
/// reported.
///
/// The condition is polled for — never waited out by a fixed sleep, and never asserted
/// against the wall clock — so what the case asserts is the status the build settled on.
async fn poll_for_end_status(router: &MultiServiceRouter, case: &str, reference: &str) -> Value {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let image = read_image(router, reference).await;
        let status = image_status(case, &image);
        if END_STATUSES.contains(&status.as_str()) {
            return image;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the build to end before the deadline, last read {image}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Read `reference` until it reports `status`, and answer the image it reported.
async fn poll_for_status(
    router: &MultiServiceRouter,
    case: &str,
    reference: &str,
    status: &str,
) -> Value {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let image = read_image(router, reference).await;
        if image_status(case, &image) == status {
            return image;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {status:?} before the deadline, last read {image}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a build a call queued is in flight — it reports a status that is not an end state —
/// and while it is, a delete of it is refused `ResourceDependencyException` and removes
/// nothing; deleting the PIPELINE meanwhile is accepted and the build goes on. Once the build
/// has ended, the delete removes it and a read of it reports it missing.
#[tokio::test]
async fn a_running_build_blocks_its_delete_until_it_has_ended() {
    let router = emulator();
    let parent_image = held_ami_id(&router).await;
    let group = held_security_group_id(&router).await;
    let component = create_component(&router, "running-build-component").await;
    let recipe = create_recipe(&router, "running-build", &parent_image, &component).await;
    let configuration =
        create_configuration(&router, "running-build-infra", &[&group], None).await;

    // (case, whether a pipeline execution queued the build)
    let rows: &[(&str, bool)] = &[
        ("a build a pipeline execution queued", true),
        ("a build a caller asked for by hand", false),
    ];
    for (case, by_pipeline) in rows {
        let pipeline = create_pipeline(
            &router,
            &format!("running-{by_pipeline}"),
            &recipe,
            &configuration,
            None,
        )
        .await;
        let build = if *by_pipeline {
            start_pipeline(&router, &pipeline, &format!("start-{by_pipeline}")).await
        } else {
            create_image(&router, &recipe, &configuration, &format!("create-{by_pipeline}")).await
        };

        // The first read of the build a call just queued reports a stage of the image
        // creation process rather than an end state.
        let queued = read_image(&router, &build).await;
        let reported = image_status(case, &queued);
        assert!(
            IN_FLIGHT_STATUSES.contains(&reported.as_str()),
            "case {case:?}: expected one of {IN_FLIGHT_STATUSES:?}, got {reported:?}"
        );

        // The delete of a build that is still running is refused, naming the ARN the request
        // carried and the workflow that is running for it.
        let (status, answer) = delete_image(&router, &build).await;
        assert_refused(
            case,
            status,
            &answer,
            400,
            RESOURCE_DEPENDENCY,
            &format!(
                "Resource dependency error: The resource ARN '{build}' has a running workflow."
            ),
        );

        // The refused delete removed nothing: the build version is still there.
        let after = read_image(&router, &build).await;
        let kept = image_status(case, &after);
        assert!(
            kept != CANCELLED_STATUS,
            "case {case:?}: expected the refused delete to leave the build running, got \
             {kept:?}"
        );

        // Deleting the PIPELINE while its build runs is accepted, and the build it started
        // carries on under its own ARN.
        let (status, answer) = delete_pipeline(&router, &pipeline).await;
        assert_ok(case, status, answer);
        let orphaned = read_image(&router, &build).await;
        let still_there = image_status(case, &orphaned);
        assert!(
            still_there != CANCELLED_STATUS,
            "case {case:?}: expected the build to continue after its pipeline was deleted, \
             got {still_there:?}"
        );

        // A cancellation ends the build, and the delete of an ended build removes it.
        let (status, answer) =
            cancel_image_creation(&router, &build, &format!("cancel-{by_pipeline}")).await;
        assert_ok(case, status, answer);
        poll_for_status(&router, case, &build, CANCELLED_STATUS).await;

        let (status, answer) = delete_image(&router, &build).await;
        let answer = assert_ok(case, status, answer);
        let deleted = text(case, &answer, "imageBuildVersionArn");
        assert_eq!(
            deleted, build,
            "case {case:?}: expected the delete to name the build version it removed, got \
             {deleted:?}"
        );

        // What was removed is gone: a read of it, and a second delete of it, report it
        // missing.
        let missing = format!("The following required resource 'Image' cannot be found: '{build}'.");
        let (status, answer) = get_image(&router, &build).await;
        assert_refused(case, status, &answer, 404, RESOURCE_NOT_FOUND, &missing);
        let (status, answer) = delete_image(&router, &build).await;
        assert_refused(case, status, &answer, 404, RESOURCE_NOT_FOUND, &missing);
    }
}

/// RULE: a build moves through the stages of image creation in the order the modelled
/// `ImageStatus` enum declares them and ends available — and a build whose tests are switched
/// off never reports the test stage, since `imageTestsEnabled` is what says tests run after
/// the image is built.
#[tokio::test]
async fn a_build_reports_the_stages_it_passes_through_in_order() {
    let router = emulator();
    let parent_image = held_ami_id(&router).await;
    let group = held_security_group_id(&router).await;
    let component = create_component(&router, "staged-component").await;
    let recipe = create_recipe(&router, "staged", &parent_image, &component).await;
    let configuration = create_configuration(&router, "staged-infra", &[&group], None).await;

    // (case, whether the build runs its tests, the name its pipeline is created under)
    let rows: &[(&str, Option<bool>, &str)] = &[
        (
            "a build whose settings say nothing about its tests",
            None,
            "staged-default-tests",
        ),
        ("a build that runs its tests", Some(true), "staged-tested"),
        (
            "a build whose tests are switched off",
            Some(false),
            "staged-untested",
        ),
    ];
    for (case, tests_enabled, name) in rows {
        let pipeline =
            create_pipeline(&router, name, &recipe, &configuration, *tests_enabled).await;
        let build = start_pipeline(&router, &pipeline, &format!("start-{name}")).await;

        // Every distinct status the build reported, in the order it reported them, read by
        // polling until it ends.
        let mut observed: Vec<String> = Vec::new();
        let deadline = Instant::now() + CONDITION_DEADLINE;
        loop {
            let image = read_image(&router, &build).await;
            let status = image_status(case, &image);
            if observed.last() != Some(&status) {
                observed.push(status.clone());
            }
            if END_STATUSES.contains(&status.as_str()) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the build to end before the deadline, observed \
                 {observed:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        let (last, stages) = observed
            .split_last()
            .unwrap_or_else(|| panic!("case {case:?}: expected at least one status"));
        assert_eq!(
            last, AVAILABLE_STATUS,
            "case {case:?}: expected the build to end available, observed {observed:?}"
        );
        // Each stage it reported is one of the statuses a running build reports, each is
        // reported once, and they come in the order the enum declares them — a stage the read
        // did not land in is simply not among them.
        let mut reached = 0;
        for stage in stages {
            let position = IN_FLIGHT_STATUSES
                .iter()
                .position(|known| known == stage)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {stage:?} is no stage of a running build")
                });
            assert!(
                position >= reached,
                "case {case:?}: expected the stages in the order the enum declares them, \
                 observed {observed:?}"
            );
            reached = position + 1;
        }
        if tests_enabled == &Some(false) {
            assert!(
                !stages.iter().any(|stage| stage == TEST_STATUS),
                "case {case:?}: expected no test stage, observed {observed:?}"
            );
        }
    }
}

/// RULE: the network an infrastructure configuration names is Amazon EC2's, resolved when the
/// build launches its instance — so a build told to use a security group or a subnet EC2 does
/// not hold ends FAILED, reporting what EC2 answered and the stage it failed in, produces no
/// AMI, and is the status its pipeline reports for its last run; a build over a network EC2
/// holds ends available with the AMI it produced.
#[tokio::test]
async fn a_build_over_a_network_ec2_does_not_hold_ends_failed() {
    let router = emulator();
    let parent_image = held_ami_id(&router).await;
    let group = held_security_group_id(&router).await;
    let subnet = held_subnet_id(&router).await;
    let component = create_component(&router, "network-component").await;
    let recipe = create_recipe(&router, "network", &parent_image, &component).await;

    // (case, the security groups the configuration names, the subnet it names, the status its
    // build ends in, the id the failure reason names)
    type Row<'row> = (
        &'row str,
        Vec<&'row str>,
        Option<&'row str>,
        &'row str,
        Option<&'row str>,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a security group id no group of the Region has",
            vec![ABSENT_SECURITY_GROUP],
            None,
            FAILED_STATUS,
            Some(ABSENT_SECURITY_GROUP),
        ),
        (
            "a subnet id no subnet of the Region has",
            vec![group.as_str()],
            Some(ABSENT_SUBNET),
            FAILED_STATUS,
            Some(ABSENT_SUBNET),
        ),
        (
            "a network EC2 holds",
            vec![group.as_str()],
            Some(subnet.as_str()),
            AVAILABLE_STATUS,
            None,
        ),
        (
            "a configuration that names no network at all",
            Vec::new(),
            None,
            AVAILABLE_STATUS,
            None,
        ),
    ];
    for (index, (case, security_group_ids, subnet_id, expected, names)) in
        rows.iter().enumerate()
    {
        let name = format!("network-{index}");
        let configuration =
            create_configuration(&router, &name, security_group_ids, *subnet_id).await;
        let pipeline = create_pipeline(&router, &name, &recipe, &configuration, None).await;
        let build = start_pipeline(&router, &pipeline, &format!("start-{name}")).await;

        let settled = poll_for_end_status(&router, case, &build).await;
        let status = image_status(case, &settled);
        assert_eq!(
            status, *expected,
            "case {case:?}: expected the build to end {expected:?}, got {settled}"
        );

        // The pipeline reports the status of the run it started, read from that run rather
        // than from anything the start wrote.
        let last_run = pipeline_last_run_status(&router, &pipeline).await;
        assert_eq!(
            last_run.as_deref(),
            Some(*expected),
            "case {case:?}: expected the pipeline to report {expected:?} for its last run, \
             got {last_run:?}"
        );

        let state = settled
            .get("state")
            .unwrap_or_else(|| panic!("case {case:?}: expected a state in {settled}"));
        match names {
            // A failed build says why it failed, naming the reference EC2 could not resolve,
            // and carries the stage the failure occurred in — and it produced no AMI.
            Some(unresolved) => {
                let reason = text(case, state, "reason");
                assert!(
                    reason.contains(unresolved),
                    "case {case:?}: expected the reason to name {unresolved:?}, got {reason:?}"
                );
                let context = state.get("failureContext").unwrap_or_else(|| {
                    panic!("case {case:?}: expected a failureContext in {state}")
                });
                let stage = text(case, context, "imageStatus");
                assert!(
                    IN_FLIGHT_STATUSES.contains(&stage.as_str()),
                    "case {case:?}: expected a stage of a running build, got {stage:?}"
                );
                assert_eq!(
                    output_amis(&settled),
                    Some(Vec::new()),
                    "case {case:?}: expected a failed build to have produced no AMI, got \
                     {settled}"
                );
            }
            // A build nothing failed reports no failure at all, and the AMI it registered.
            None => {
                assert!(
                    state.get("reason").is_none() && state.get("failureContext").is_none(),
                    "case {case:?}: expected no failure reported, got {state}"
                );
                let amis = output_amis(&settled).unwrap_or_default();
                assert_eq!(
                    amis.len(),
                    1,
                    "case {case:?}: expected the one AMI the build produced, got {settled}"
                );
            }
        }
    }
}
