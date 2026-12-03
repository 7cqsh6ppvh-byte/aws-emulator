// SPDX-License-Identifier: CC0-1.0

//! What an `UpdateStack` does to the `AWS::CodeBuild::Project` a stack already created, over
//! the two services it takes to decide: CloudFormation applies the change, CodeBuild owns the
//! project and answers for it afterwards.
//!
//! RULE under test: **a property of a declared resource that the OWNING service's own update
//! call takes a member for is applied to the resource that already exists through that call —
//! the deployment reaches `UPDATE_COMPLETE`, the resource keeps the identity its create gave
//! it (so every stack output and everything else addressing it stays valid), and the owning
//! service reports the declared value; only a property that call has no member for is fixed
//! when the resource is made, so a declaration restating one REPLACES the resource.**
//!
//! For a build project that reading comes from `UpdateProject`'s own member list
//! (`smithy_query(query="operation", operation="UpdateProject")` of the codebuild model):
//! "Changes the settings of a build project", where every optional member is the replacement
//! for the setting it names — its description, source, artifacts, cache, environment, service
//! role, timeouts, encryption key, tags, VPC configuration, file-system locations, batch
//! configuration and concurrency limit — and the project's `name` is the one thing it cannot
//! change ("You cannot change a build project's name"). So the NAME is the only property of
//! the type whose change replaces the project.
//!
//! The rows differ along what the rule generalises over: which property is restated (a long
//! inline string, a short one, an enum, a number at each published bound, a list of modelled
//! structures, a map-spelled tag set), whether the restated property is nested inside a
//! declared structure, and how many properties one deployment restates at once.
//!
//! Two crates have to agree for the rule to hold (CloudFormation makes the calls, CodeBuild
//! serves them and answers for the project afterwards), so the suite lives here rather than in
//! either crate.
//!
//! Nothing here waits out a span: every stack is polled until it rests in a terminal status or
//! a generous deadline passes ([`settled_stack`]).
//!
//! The awsQuery form encoder and the XML element readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{form_encode, opt_element, outputs_of, pairs_of};

/// The Region every stack here deploys in, which is the Region its project is created in and
/// the one that project's ARN carries.
const REGION: &str = "us-west-2";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// How long a wait for a stack to reach a terminal status may run before the suite calls it a
/// failure. Generous by design: what is asserted is WHICH status the stack rests in and what
/// the owning service then holds, not how fast the host got there.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait before looking at the stack again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The terminal `StackStatus` values this suite reads, from the model's own `StackStatus`
/// enum: the status a completed create rests in and the one a completed update rests in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The `ResourceStatus` a resource an update applied rests in.
const RESOURCE_UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The bounds `UpdateProject`'s own members publish, each read from the shape it targets
/// (`smithy_query(query="shape", shape="BuildTimeOut,TimeOut,ProjectDescription")`):
/// `timeoutInMinutes` is a `BuildTimeOut`, `@range(min: 5, max: 2160)`;
/// `queuedTimeoutInMinutes` is a `TimeOut`, `@range(min: 5, max: 480)`; a `description` is a
/// `ProjectDescription`, `@length(min: 0, max: 255)`.
const MIN_BUILD_TIMEOUT: i64 = 5;
const MAX_BUILD_TIMEOUT: i64 = 2_160;
const MIN_QUEUED_TIMEOUT: i64 = 5;
const MAX_QUEUED_TIMEOUT: i64 = 480;
const MAX_DESCRIPTION: usize = 255;

/// The `ComputeType` and `EnvironmentType` members the rows that restate a build environment
/// move to, from those enums' own value lists
/// (`smithy_query(query="shape", shape="ComputeType,EnvironmentType")`). Each row takes a
/// member the issue that led here did not cite.
const BUILD_GENERAL1_SMALL: &str = "BUILD_GENERAL1_SMALL";
const BUILD_GENERAL1_2XLARGE: &str = "BUILD_GENERAL1_2XLARGE";
const LINUX_CONTAINER: &str = "LINUX_CONTAINER";
const ARM_CONTAINER: &str = "ARM_CONTAINER";

/// A `CacheType` member a row moves the project's cache to, from that enum's own values
/// (`NO_CACHE | S3 | LOCAL`).
const LOCAL_CACHE: &str = "LOCAL";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_codebuild_codebuild_20161006::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which
/// is what routes the request and what each handler reads its Region from. The signature is
/// never checked: this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one CodeBuild operation over its awsJson1_1 wire.
async fn codebuild(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("codebuild.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("CodeBuild_20161006.{operation}"))
        .header("authorization", authorization("codebuild"))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// The ARN a build project of `name` carries: the same total function of the Region, the
/// account and the name CodeBuild itself keys a project by.
fn project_arn(name: &str) -> String {
    format!("arn:aws:codebuild:{REGION}:{ACCOUNT}:project/{name}")
}

/// The stack as `DescribeStacks` answers it once its operation has reached a terminal status —
/// looked at again until it rests there or [`TERMINAL_DEADLINE`] passes, so what the suite
/// asserts never turns on how fast the host ran.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (code, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks must answer 200, got {code} {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack} to rest in a terminal status within \
             {TERMINAL_DEADLINE:?}, last read {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Deploy `template` as `stack` and assert it settles `CREATE_COMPLETE`, answering the stack's
/// own description.
async fn created(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) -> String {
    let (code, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Tags.member.1.Key", "Suite"),
            ("Tags.member.1.Value", "codebuild-in-place"),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {answered}"
    );
    let described = settled_stack(router, case, stack).await;
    let settled = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled, CREATE_COMPLETE,
        "case {case:?}: expected the create to settle {CREATE_COMPLETE}, got {settled:?} \
         ({described})"
    );
    described
}

/// Apply `template` to `stack` and assert the update settles `UPDATE_COMPLETE`, answering the
/// stack's own description. The reason the stack carries is reported on failure: that is where
/// a resource the deployment could not change states what refused it.
async fn updated(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) -> String {
    let (code, answered) = cloudformation(
        router,
        "UpdateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Tags.member.1.Key", "Suite"),
            ("Tags.member.1.Value", "codebuild-in-place"),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack must answer 200, got {code} {answered}"
    );
    let described = settled_stack(router, case, stack).await;
    let settled = opt_element(&described, "StackStatus").unwrap_or_default();
    assert_eq!(
        settled, UPDATE_COMPLETE,
        "case {case:?}: expected the update to settle {UPDATE_COMPLETE}, got {settled:?} \
         ({described}); the resource reasons it reported were {:?}",
        resource_reasons(router, stack).await
    );
    described
}

/// What the stack's own resource records say about each resource's status and why — read only
/// to put in a failure message, so a refused change states itself rather than the suite
/// reporting a bare status.
async fn resource_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<(String, String)> {
    let (_, resources) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    pairs_of(&resources, "ResourceStatus", "ResourceStatusReason")
        .into_iter()
        .collect()
}

/// The `ResourceStatus` the stack records for the logical resource `logical_id`.
async fn resource_status(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let (code, resources) = cloudformation(
        router,
        "DescribeStackResources",
        &[("StackName", stack), ("LogicalResourceId", logical_id)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackResources must answer 200, got {code} {resources}"
    );
    opt_element(&resources, "ResourceStatus").unwrap_or_default()
}

/// The project CodeBuild holds under `name`, or `None` where it reports the name in
/// `projectsNotFound` — the answer's own partition, read the way a client reads it.
async fn held_project(router: &MultiServiceRouter, case: &str, name: &str) -> Option<Value> {
    let (code, answered) = codebuild(router, "BatchGetProjects", &json!({ "names": [name] })).await;
    assert_eq!(
        code, 200,
        "case {case:?}: BatchGetProjects must answer 200 for {name}, got {code} {answered}"
    );
    answered
        .get("projects")
        .and_then(Value::as_array)
        .and_then(|projects| projects.first())
        .cloned()
}

/// The value a dotted `path` addresses in `record` (`source.buildspec`,
/// `environment.computeType`), or `Value::Null` where the record carries nothing there.
fn at(record: &Value, path: &str) -> Value {
    let mut here = record;
    for segment in path.split('.') {
        here = match here.get(segment) {
            Some(value) => value,
            None => return Value::Null,
        };
    }
    here.clone()
}

/// The template every row deploys: the project `properties` declares, with the handles the
/// type publishes as outputs.
fn project_template(properties: Value) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Project": {"Type": "AWS::CodeBuild::Project", "Properties": properties},
        },
        "Outputs": {
            "ProjectRef": {"Value": {"Ref": "Project"}},
            "ProjectArn": {"Value": {"Fn::GetAtt": ["Project", "Arn"]}},
        },
    })
    .to_string()
}

/// The buildspec every row starts from.
const BASE_BUILDSPEC: &str = "version: 0.2\nphases:\n  build:\n    commands:\n      - make\n";

/// The project every row starts from: a `NO_SOURCE` project with an inline buildspec, a
/// container environment, one environment variable, a timeout and two tags.
fn base_project(name: &str) -> Value {
    json!({
        "Name": name,
        "Description": "builds the orders image",
        "ServiceRole": format!("arn:aws:iam::{ACCOUNT}:role/orders-codebuild"),
        "Source": {"Type": "NO_SOURCE", "BuildSpec": BASE_BUILDSPEC},
        "Artifacts": {"Type": "NO_ARTIFACTS"},
        "Environment": {
            "Type": LINUX_CONTAINER,
            "Image": "aws/codebuild/amazonlinux2-x86_64-standard:5.0",
            "ComputeType": BUILD_GENERAL1_SMALL,
            "EnvironmentVariables": [{"Name": "REPO", "Value": "orders", "Type": "PLAINTEXT"}],
        },
        "TimeoutInMinutes": 30,
        "Tags": [{"Key": "Owner", "Value": "orders"}, {"Key": "Tier", "Value": "staging"}],
    })
}

/// One row of the in-place table.
struct InPlaceRow {
    case: &'static str,
    /// The stack this row deploys, and the name its project is declared under.
    stack: &'static str,
    project: &'static str,
    /// The project's properties as the UPDATE declares them: the base project with the one
    /// thing this row restates.
    updated: fn(&str) -> Value,
    /// What `BatchGetProjects` must then report, as `(dotted path, value)` pairs in
    /// CodeBuild's own member spelling.
    reported: fn() -> Vec<(&'static str, Value)>,
}

/// Every in-place row, differing along which property is restated, whether it is nested inside
/// a declared structure, the value it takes (a bound at each end, an enum member, a longer
/// list) and how many properties change at once.
fn in_place_rows() -> Vec<InPlaceRow> {
    vec![
        InPlaceRow {
            case: "the inline buildspec rewritten, which is what the report that led here cited",
            stack: "codebuild-in-place-buildspec",
            project: "codebuild-in-place-buildspec-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Source"]["BuildSpec"] =
                    json!("version: 0.2\nphases:\n  build:\n    commands:\n      - make test\n");
                properties
            },
            reported: || {
                vec![(
                    "source.buildspec",
                    json!("version: 0.2\nphases:\n  build:\n    commands:\n      - make test\n"),
                )]
            },
        },
        InPlaceRow {
            case: "the description replaced, the other property that report cited",
            stack: "codebuild-in-place-description",
            project: "codebuild-in-place-description-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Description"] = json!("builds and publishes the orders image");
                properties
            },
            reported: || {
                vec![(
                    "description",
                    json!("builds and publishes the orders image"),
                )]
            },
        },
        InPlaceRow {
            case: "a description at the longest length its own shape admits",
            stack: "codebuild-in-place-long-description",
            project: "codebuild-in-place-long-description-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Description"] = json!("d".repeat(MAX_DESCRIPTION));
                properties
            },
            reported: || vec![("description", json!("d".repeat(MAX_DESCRIPTION)))],
        },
        InPlaceRow {
            case: "the build environment moved to another image, compute size and container \
                   type, which restates three members of a nested structure",
            stack: "codebuild-in-place-environment",
            project: "codebuild-in-place-environment-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Environment"]["Image"] =
                    json!("aws/codebuild/amazonlinux2-aarch64-standard:3.0");
                properties["Environment"]["ComputeType"] = json!(BUILD_GENERAL1_2XLARGE);
                properties["Environment"]["Type"] = json!(ARM_CONTAINER);
                properties
            },
            reported: || {
                vec![
                    (
                        "environment.image",
                        json!("aws/codebuild/amazonlinux2-aarch64-standard:3.0"),
                    ),
                    ("environment.computeType", json!(BUILD_GENERAL1_2XLARGE)),
                    ("environment.type", json!(ARM_CONTAINER)),
                ]
            },
        },
        InPlaceRow {
            case: "a second environment variable declared, which lengthens a list of modelled \
                   structures inside a nested structure",
            stack: "codebuild-in-place-variables",
            project: "codebuild-in-place-variables-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Environment"]["EnvironmentVariables"] = json!([
                    {"Name": "REPO", "Value": "orders", "Type": "PLAINTEXT"},
                    {"Name": "STAGE", "Value": "prod", "Type": "PLAINTEXT"},
                ]);
                properties
            },
            reported: || {
                vec![(
                    "environment.environmentVariables",
                    json!([
                        {"name": "REPO", "value": "orders", "type": "PLAINTEXT"},
                        {"name": "STAGE", "value": "prod", "type": "PLAINTEXT"},
                    ]),
                )]
            },
        },
        InPlaceRow {
            case: "both timeouts raised to the ceilings their own shapes publish",
            stack: "codebuild-in-place-ceilings",
            project: "codebuild-in-place-ceilings-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["TimeoutInMinutes"] = json!(MAX_BUILD_TIMEOUT);
                properties["QueuedTimeoutInMinutes"] = json!(MAX_QUEUED_TIMEOUT);
                properties
            },
            reported: || {
                vec![
                    ("timeoutInMinutes", json!(MAX_BUILD_TIMEOUT)),
                    ("queuedTimeoutInMinutes", json!(MAX_QUEUED_TIMEOUT)),
                ]
            },
        },
        InPlaceRow {
            case: "both timeouts lowered to the floors their own shapes publish",
            stack: "codebuild-in-place-floors",
            project: "codebuild-in-place-floors-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["TimeoutInMinutes"] = json!(MIN_BUILD_TIMEOUT);
                properties["QueuedTimeoutInMinutes"] = json!(MIN_QUEUED_TIMEOUT);
                properties
            },
            reported: || {
                vec![
                    ("timeoutInMinutes", json!(MIN_BUILD_TIMEOUT)),
                    ("queuedTimeoutInMinutes", json!(MIN_QUEUED_TIMEOUT)),
                ]
            },
        },
        InPlaceRow {
            case: "a cache declared where the project had none, which adds a structure the \
                   create never carried",
            stack: "codebuild-in-place-cache",
            project: "codebuild-in-place-cache-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Cache"] =
                    json!({"Type": LOCAL_CACHE, "Modes": ["LOCAL_SOURCE_CACHE"]});
                properties
            },
            reported: || {
                vec![
                    ("cache.type", json!(LOCAL_CACHE)),
                    ("cache.modes", json!(["LOCAL_SOURCE_CACHE"])),
                ]
            },
        },
        InPlaceRow {
            case: "the source replaced by one of another type, with the buildspec under the \
                   member CodeBuild spells it with",
            stack: "codebuild-in-place-source",
            project: "codebuild-in-place-source-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Source"] = json!({
                    "Type": "S3",
                    "Location": "orders-sources/app.zip",
                    "BuildSpec": "version: 0.2\nphases:\n  build:\n    commands:\n      - ls\n",
                });
                properties["SourceVersion"] = json!("2");
                properties
            },
            reported: || {
                vec![
                    ("source.type", json!("S3")),
                    ("source.location", json!("orders-sources/app.zip")),
                    (
                        "source.buildspec",
                        json!("version: 0.2\nphases:\n  build:\n    commands:\n      - ls\n"),
                    ),
                    ("sourceVersion", json!("2")),
                ]
            },
        },
        InPlaceRow {
            case: "several properties restated by one deployment, the concurrency limit and \
                   the badge among them",
            stack: "codebuild-in-place-several",
            project: "codebuild-in-place-several-project",
            updated: |name| {
                let mut properties = base_project(name);
                properties["Description"] = json!("rebuilt nightly");
                properties["Source"]["BuildSpec"] = json!("version: 0.2");
                properties["Environment"]["ComputeType"] = json!(BUILD_GENERAL1_2XLARGE);
                properties["ConcurrentBuildLimit"] = json!(3);
                properties["BadgeEnabled"] = json!(true);
                properties["TimeoutInMinutes"] = json!(45);
                properties
            },
            reported: || {
                vec![
                    ("description", json!("rebuilt nightly")),
                    ("source.buildspec", json!("version: 0.2")),
                    ("environment.computeType", json!(BUILD_GENERAL1_2XLARGE)),
                    ("concurrentBuildLimit", json!(3)),
                    ("badge.badgeEnabled", json!(true)),
                    ("timeoutInMinutes", json!(45)),
                ]
            },
        },
    ]
}

/// Every in-place row: the update reaches `UPDATE_COMPLETE` with the resource itself
/// `UPDATE_COMPLETE`, the project keeps the name and ARN its create published (so the stack's
/// `Ref` and `Fn::GetAtt` publish the same handles as before), and CodeBuild reports the
/// declared values for the project under that unchanged name.
#[tokio::test]
async fn a_project_property_the_update_api_takes_is_applied_in_place() {
    for row in in_place_rows() {
        let case = row.case;
        let router = build_router();
        let arn = project_arn(row.project);

        let described = created(
            &router,
            case,
            row.stack,
            &project_template(base_project(row.project)),
        )
        .await;
        let outputs = outputs_of(&described);
        assert_eq!(
            outputs.get("ProjectRef").map(String::as_str),
            Some(row.project),
            "case {case:?}: expected the create to publish the project name, got {outputs:?}"
        );
        assert_eq!(
            outputs.get("ProjectArn").map(String::as_str),
            Some(arn.as_str()),
            "case {case:?}: expected the create to publish {arn}, got {outputs:?}"
        );

        let described = updated(
            &router,
            case,
            row.stack,
            &project_template((row.updated)(row.project)),
        )
        .await;
        let outputs = outputs_of(&described);
        assert_eq!(
            outputs.get("ProjectRef").map(String::as_str),
            Some(row.project),
            "case {case:?}: an in-place update keeps the project's name, so ProjectRef must \
             still be {:?}, got {outputs:?}",
            row.project
        );
        assert_eq!(
            outputs.get("ProjectArn").map(String::as_str),
            Some(arn.as_str()),
            "case {case:?}: an in-place update keeps the project's ARN, so ProjectArn must \
             still be {arn}, got {outputs:?}"
        );
        let status = resource_status(&router, case, row.stack, "Project").await;
        assert_eq!(
            status, RESOURCE_UPDATE_COMPLETE,
            "case {case:?}: expected the resource itself to rest in \
             {RESOURCE_UPDATE_COMPLETE}, got {status:?}"
        );

        let record = held_project(&router, case, row.project)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: CodeBuild holds no project for {arn}"));
        assert_eq!(
            record["name"].as_str(),
            Some(row.project),
            "case {case:?}: the project keeps the name it was created under, got {record}"
        );
        assert_eq!(
            record["arn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the project to still carry {arn}, got {record}"
        );
        for (path, expected) in (row.reported)() {
            assert_eq!(
                at(&record, path),
                expected,
                "case {case:?}: expected CodeBuild to report {path} as {expected}, got {record}"
            );
        }
    }
}

/// The tag rows read their own expectation: `UpdateProject$tags` is "an updated list of tag
/// key and value pairs associated with this build project" and CodeBuild publishes no tagging
/// call of its own, so the set the project carries after the update is exactly the one the
/// declaration states plus the tags CloudFormation gives every resource it manages — a key the
/// declaration dropped is gone.
#[tokio::test]
async fn a_restated_tag_set_reaches_the_project_through_the_same_update() {
    let rows = [
        (
            "the tag set restated as a list",
            "codebuild-in-place-tag-list-set",
            "codebuild-in-place-tag-list-set-project",
            json!([{"Key": "Tier", "Value": "prod"}]),
        ),
        (
            "the tag set restated as a map",
            "codebuild-in-place-tag-map-set",
            "codebuild-in-place-tag-map-set-project",
            json!({"Tier": "prod"}),
        ),
    ];

    for (case, stack, project, tags) in rows {
        let router = build_router();
        created(&router, case, stack, &project_template(base_project(project))).await;
        let record = held_project(&router, case, project)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: CodeBuild holds no project {project}"));
        assert_eq!(
            tag_value(&record, "Owner").as_deref(),
            Some("orders"),
            "case {case:?}: expected the create to apply the declared tags, got {record}"
        );

        let mut properties = base_project(project);
        properties["Tags"] = tags;
        updated(&router, case, stack, &project_template(properties)).await;

        let record = held_project(&router, case, project)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: CodeBuild holds no project {project}"));
        assert_eq!(
            tag_value(&record, "Tier").as_deref(),
            Some("prod"),
            "case {case:?}: expected the restated tag value, got {record}"
        );
        assert_eq!(
            tag_value(&record, "Owner"),
            None,
            "case {case:?}: expected the key the declaration dropped to be gone, got {record}"
        );
        // CloudFormation's own record of what it manages is on the resource either way.
        assert_eq!(
            tag_value(&record, "aws:cloudformation:logical-id").as_deref(),
            Some("Project"),
            "case {case:?}: expected CloudFormation's own logical-id tag, got {record}"
        );
    }
}

/// The value a project's reported `tags` list carries for `key`, or `None` where the list has
/// no entry for it.
fn tag_value(record: &Value, key: &str) -> Option<String> {
    record
        .get("tags")
        .and_then(Value::as_array)?
        .iter()
        .find(|tag| tag.get("key").and_then(Value::as_str) == Some(key))
        .and_then(|tag| tag.get("value").and_then(Value::as_str))
        .map(str::to_string)
}

/// The same project, kept: an in-place update does not recreate it, so the BUILDS CodeBuild
/// holds for the project a stack manages survive a deployment that changes its settings — the
/// observable difference between changing a project and replacing it.
#[tokio::test]
async fn an_in_place_update_keeps_the_builds_the_project_already_has() {
    let case = "a build started before the update is still the project's afterwards";
    let stack = "codebuild-in-place-retained-builds";
    let project = "codebuild-in-place-retained-builds-project";
    let router = build_router();

    created(&router, case, stack, &project_template(base_project(project))).await;

    let (code, build) = codebuild(&router, "StartBuild", &json!({"projectName": project})).await;
    assert_eq!(
        code, 200,
        "case {case:?}: StartBuild on the stack's own project must answer 200, got {code} {build}"
    );
    let build_id = build["build"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no build id in {build}"))
        .to_string();

    let mut properties = base_project(project);
    properties["Description"] = json!("builds the orders image, now with tests");
    properties["Source"]["BuildSpec"] = json!("version: 0.2\nphases:\n  build:\n    commands:\n      - make test\n");
    updated(&router, case, stack, &project_template(properties)).await;

    let (code, listed) = codebuild(
        &router,
        "ListBuildsForProject",
        &json!({"projectName": project}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListBuildsForProject must answer 200, got {code} {listed}"
    );
    let ids: Vec<&str> = listed["ids"]
        .as_array()
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert!(
        ids.contains(&build_id.as_str()),
        "case {case:?}: expected the build {build_id} the project already had to still be \
         listed for it, got {listed}"
    );
}

/// The boundary of the rule: the project's NAME is the one property `UpdateProject` cannot
/// change ("You cannot change a build project's name"), so a declaration that renames it
/// REPLACES the project — the stack publishes the new name and ARN, CodeBuild answers for the
/// project under that name, and the project it replaced is released in the deployment's
/// cleanup phase.
#[tokio::test]
async fn renaming_the_project_replaces_it_instead() {
    let case = "the project renamed, its name being the one thing UpdateProject cannot change";
    let stack = "codebuild-replacement-rename";
    let before = "codebuild-replacement-rename-project";
    let after = "codebuild-replacement-renamed-project";
    let router = build_router();

    let described = created(&router, case, stack, &project_template(base_project(before))).await;
    assert_eq!(
        outputs_of(&described).get("ProjectRef").map(String::as_str),
        Some(before),
        "case {case:?}: expected the create to publish {before}, got {described}"
    );

    let described = updated(&router, case, stack, &project_template(base_project(after))).await;
    let outputs = outputs_of(&described);
    assert_eq!(
        outputs.get("ProjectRef").map(String::as_str),
        Some(after),
        "case {case:?}: a replacement publishes the new project's name, got {outputs:?}"
    );
    assert_eq!(
        outputs.get("ProjectArn").map(String::as_str),
        Some(project_arn(after).as_str()),
        "case {case:?}: a replacement publishes the new project's ARN, got {outputs:?}"
    );

    let record = held_project(&router, case, after)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: CodeBuild holds no project {after}"));
    assert_eq!(
        record["arn"].as_str(),
        Some(project_arn(after).as_str()),
        "case {case:?}: expected the replacement to carry its own ARN, got {record}"
    );
    assert_eq!(
        held_project(&router, case, before).await,
        None,
        "case {case:?}: the project the update replaced is taken down in the cleanup phase, so \
         CodeBuild must hold nothing under {before}"
    );
}
