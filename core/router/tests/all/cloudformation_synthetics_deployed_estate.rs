// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that reaches `CREATE_COMPLETE` has really provisioned its
//! `AWS::Synthetics::Canary` and `AWS::Synthetics::Group`, and the outputs it advertises for
//! them carry the values Amazon CloudWatch Synthetics itself answers.
//!
//! The rule under test: **a stack in `CREATE_COMPLETE` has created every resource it declares
//! in the service that OWNS it, so an independent read of the resource through that service's
//! own API resolves it; and every declared `Outputs` entry of such a stack is reported with
//! BOTH its `OutputKey` and the resolved `OutputValue` — a `Ref` resolving to the resource's
//! physical id and an `Fn::GetAtt` to the named attribute as the owning service reports it.**
//! For these two types the published attributes are values only that service can draw (the
//! canary's `Id` is the UUID it mints, its `State` the lifecycle state it reports, the layer
//! ARN it stored the script in, and the group's `Id` the short token its ARN is built around),
//! so each is read off its own answer rather than computed, and the converse holds too: once
//! the stack is deleted, that service no longer holds either resource.
//!
//! Two crates have to agree for the rule to hold (CloudFormation submits the template, decides
//! each name, makes the calls and publishes the outputs; Synthetics serves them and holds the
//! canary and the group), so the suite lives here: a crate-local test can only ever see one
//! side of it.
//!
//! The rows differ along what the rule generalises over: the Region deployed in, the resources
//! one body declares (a canary with its role and artifact bucket, a group on its own, both
//! together), each resource's logical id, whether the declaration NAMES the resource or leaves
//! CloudFormation to generate the name, whether it carries tags, whether it asks for the canary
//! to be started after creation, which readers the outputs publish each value through, and the
//! template spelling (JSON with long-form intrinsics and YAML with the short-form tags).
//!
//! Nothing here is asserted about elapsed time: what is waited for is the stack reaching a
//! TERMINAL status, looked at again until it does ([`settled_stack`]).
//!
//! The awsQuery form encoder and the XML readers are the test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of, path_encode, physical_ids_of};

/// How long a wait for a stack to reach a TERMINAL status may run before the suite calls it a
/// failure. What is waited for is the CONDITION — the stack out of its `_IN_PROGRESS` statuses
/// — and the deadline is only a safety net so a wait that will never be satisfied still ends.
/// It is far above every clock-owed span involved, so a loaded host cannot decide the outcome.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition that is not satisfied yet.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Amazon CloudWatch Synthetics' signing name, which is also its ARN namespace (that model's
/// own `sigv4Name` and `awsService.arnNamespace`).
const SYNTHETICS: &str = "synthetics";

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// A runtime version Synthetics publishes, taken from that service's own
/// `DescribeRuntimeVersions` catalogue: a canary can only be created on one it publishes.
const RUNTIME_VERSION: &str = "syn-nodejs-puppeteer-9.0";

/// The canary configuration every row that declares one states, which that service's own read
/// then has to answer: the entry point of the inline script, how often the canary runs, and
/// whether the resources it provisioned go with it.
const CANARY_HANDLER: &str = "pageLoadBlueprint.handler";
const CANARY_SCHEDULE: &str = "rate(0 minute)";
const CANARY_CLEANUP: &str = "AUTOMATIC";

/// The reserved tag-key namespace CloudFormation records its own three tags in, which neither
/// of these two types' registry schemas admits (`cloudFormationSystemTags: false`): a canary
/// and a group a stack creates carry the tags a client can see it asked for and nothing else.
const RESERVED_TAG_PREFIX: &str = "aws:";

/// The emulator with the four services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here; the in-process callbacks CloudFormation makes sign their requests either way (the
/// credential scope is what routes them).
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
        service_com_amazonaws_synthetics_synthetics::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(String, String)],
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
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// [`cloudformation`] for a call whose only member is the stack it addresses.
async fn on_stack(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    stack_name: &str,
) -> (u16, String) {
    cloudformation(
        router,
        region,
        action,
        &[("StackName".to_string(), stack_name.to_string())],
    )
    .await
}

/// Call one Synthetics operation over its restJson1 wire, signed for `region`.
async fn synthetics(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(document) => serde_json::to_vec(document).expect("the request body serializes"),
        None => Vec::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{SYNTHETICS}.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(SYNTHETICS, region))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Synthetics' own read of ONE canary (`GET /canary/{Name}`), as `(status, Canary)`.
async fn get_canary(router: &MultiServiceRouter, region: &str, name: &str) -> (u16, Value) {
    let (status, answered) = synthetics(
        router,
        region,
        "GET",
        &format!("/canary/{}", path_encode(name)),
        None,
    )
    .await;
    let canary = answered.get("Canary").cloned().unwrap_or(Value::Null);
    (status, canary)
}

/// Synthetics' own read of ONE group (`GET /group/{GroupIdentifier}`), as `(status, Group)`.
async fn get_group(router: &MultiServiceRouter, region: &str, identifier: &str) -> (u16, Value) {
    let (status, answered) = synthetics(
        router,
        region,
        "GET",
        &format!("/group/{}", path_encode(identifier)),
        None,
    )
    .await;
    let group = answered.get("Group").cloned().unwrap_or(Value::Null);
    (status, group)
}

/// Every group Synthetics holds for the account, out of its own `ListGroups` (`POST /groups`),
/// paged to the end with the token that call issues: the summary of each group, keyed by name.
async fn listed_groups(
    router: &MultiServiceRouter,
    region: &str,
    max_results: Option<i64>,
) -> BTreeMap<String, Value> {
    let mut found = BTreeMap::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = serde_json::Map::new();
        if let Some(max) = max_results {
            request.insert("MaxResults".to_string(), Value::from(max));
        }
        if let Some(next) = &token {
            request.insert("NextToken".to_string(), Value::String(next.clone()));
        }
        let (status, answered) = synthetics(
            router,
            region,
            "POST",
            "/groups",
            Some(&Value::Object(request)),
        )
        .await;
        assert_eq!(
            status, 200,
            "ListGroups in {region} must answer 200, got {status} with {answered}"
        );
        let page: Vec<Value> = answered
            .get("Groups")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(max) = max_results {
            assert!(
                i64::try_from(page.len()).unwrap_or(i64::MAX) <= max,
                "ListGroups must report at most MaxResults={max} groups a page, got {}",
                page.len()
            );
        }
        for summary in page {
            let name = summary
                .get("Name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            assert!(
                found.insert(name.clone(), summary.clone()).is_none(),
                "ListGroups must report each group once across its pages, {name:?} came twice"
            );
        }
        token = answered
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            return found;
        }
    }
}

/// The stack's status once it is no longer `*_IN_PROGRESS`, with the `DescribeStacks` answer it
/// was read from: looked at again until it settles or [`TERMINAL_DEADLINE`] passes, so what the
/// suite waits for is the CONDITION rather than a span of the host's clock.
async fn settled_stack(
    router: &MultiServiceRouter,
    region: &str,
    stack_name: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, described) = on_stack(router, region, "DescribeStacks", stack_name).await;
        assert_eq!(
            status, 200,
            "DescribeStacks({stack_name}) must answer 200, got {status} with body {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return (reached, described);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The same wait for a stack being DELETED, which ends with the stack gone: a `DescribeStacks`
/// naming a stack by NAME stops resolving one that was deleted, which is the condition this
/// waits for — or a terminal status that is not a deletion in progress, which the caller then
/// judges. The deadline is the same safety net.
async fn deleted_stack(router: &MultiServiceRouter, region: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (status, described) = on_stack(router, region, "DescribeStacks", stack_name).await;
        if status != 200 {
            return described;
        }
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return described;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Which reading of the owning service's own answer one declared output must equal.
#[derive(Clone, Copy, Debug)]
enum Expect {
    /// The canary's name, which is what its `Ref` returns.
    CanaryName,
    /// `Fn::GetAtt <canary>.Id`: the UUID Synthetics minted.
    CanaryId,
    /// `Fn::GetAtt <canary>.State`: the lifecycle state that service reports.
    CanaryState,
    /// `Fn::GetAtt <canary>.Code.SourceLocationArn`: the layer it stored the script in.
    CanarySourceLocation,
    /// The group's name, which is what its `Ref` returns.
    GroupName,
    /// `Fn::GetAtt <group>.Id`: the id Synthetics minted.
    GroupId,
    /// `Fn::GetAtt <role>.Arn`: an ARN of the IAM role, which is not Synthetics' to answer and
    /// is judged by its form alone.
    RoleArn,
}

/// One row: a template declaring Synthetics resources, and what the row says must be read back.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region each ARN carries.
    region: &'static str,
    /// The template body.
    template: String,
    /// The canary's logical id, where the row declares one.
    canary_logical: Option<&'static str>,
    /// The group's logical id, where the row declares one.
    group_logical: Option<&'static str>,
    /// The state Synthetics must report the canary in once the stack has settled.
    canary_state: &'static str,
    /// The tags the group's declaration asks for, which that service must then hold on it.
    group_tags: &'static [(&'static str, &'static str)],
    /// Every output the template declares, and which reading of the owning service's answer it
    /// must carry.
    outputs: &'static [(&'static str, Expect)],
}

/// The `AWS::IAM::Role` a canary runs as: trusted by Lambda, which is the principal
/// `CreateCanary`'s own `ExecutionRoleArn` documents ("this role must include
/// `lambda.amazonaws.com` as a principal in the trust policy").
fn execution_role() -> Value {
    json!({
        "Type": "AWS::IAM::Role",
        "Properties": {
            "AssumeRolePolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{
                    "Action": "sts:AssumeRole",
                    "Effect": "Allow",
                    "Principal": { "Service": "lambda.amazonaws.com" },
                }],
            },
        },
    })
}

/// The canary declaration a row deploys: its code as the inline script the type takes, its
/// artifact location built from the stack's own bucket and its execution role read off the
/// stack's own role. `name` is `None` for a row that leaves the name to CloudFormation.
fn canary(name: Option<&str>, started: bool) -> Value {
    let mut properties = serde_json::Map::new();
    if let Some(name) = name {
        properties.insert("Name".to_string(), Value::String(name.to_string()));
    }
    properties.insert(
        "Code".to_string(),
        json!({
            "Handler": CANARY_HANDLER,
            "Script": "exports.handler = async () => {};",
        }),
    );
    properties.insert(
        "ArtifactS3Location".to_string(),
        json!({ "Fn::Sub": "s3://${Bucket}" }),
    );
    properties.insert(
        "ExecutionRoleArn".to_string(),
        json!({ "Fn::GetAtt": ["Role", "Arn"] }),
    );
    properties.insert(
        "Schedule".to_string(),
        json!({ "Expression": CANARY_SCHEDULE }),
    );
    properties.insert(
        "RuntimeVersion".to_string(),
        Value::String(RUNTIME_VERSION.to_string()),
    );
    properties.insert("StartCanaryAfterCreation".to_string(), Value::Bool(started));
    properties.insert(
        "ProvisionedResourceCleanup".to_string(),
        Value::String(CANARY_CLEANUP.to_string()),
    );
    json!({ "Type": "AWS::Synthetics::Canary", "Properties": Value::Object(properties) })
}

fn rows() -> Vec<Row> {
    vec![
        // The reported canary stack: the bucket, the role and the canary, with the four
        // outputs the defect reported keys without values.
        Row {
            case: "a named canary with its role and bucket, four outputs",
            region: "us-west-2",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Bucket": { "Type": "AWS::S3::Bucket" },
                    "Role": execution_role(),
                    "Canary": canary(Some("cfn-syn-named-canary"), false),
                },
                "Outputs": {
                    "CanaryName": { "Value": { "Ref": "Canary" } },
                    "CanaryId": { "Value": { "Fn::GetAtt": ["Canary", "Id"] } },
                    "CanaryState": { "Value": { "Fn::GetAtt": ["Canary", "State"] } },
                    "RoleArn": { "Value": { "Fn::GetAtt": ["Role", "Arn"] } },
                },
            })
            .to_string(),
            canary_logical: Some("Canary"),
            group_logical: None,
            canary_state: "READY",
            group_tags: &[],
            outputs: &[
                ("CanaryName", Expect::CanaryName),
                ("CanaryId", Expect::CanaryId),
                ("CanaryState", Expect::CanaryState),
                ("RoleArn", Expect::RoleArn),
            ],
        },
        // A group on its own, in another Region, with tags and both readers of its identity
        // published side by side.
        Row {
            case: "a tagged group alone, Ref beside Fn::GetAtt Id",
            region: "eu-central-1",
            template: json!({
                "Resources": {
                    "Group": {
                        "Type": "AWS::Synthetics::Group",
                        "Properties": {
                            "Name": "cfn-syn-group",
                            "Tags": [
                                { "Key": "owner", "Value": "observability" },
                                { "Key": "tier", "Value": "canaries" },
                            ],
                        },
                    },
                },
                "Outputs": {
                    "GroupName": { "Value": { "Ref": "Group" } },
                    "GroupId": { "Value": { "Fn::GetAtt": ["Group", "Id"] } },
                },
            })
            .to_string(),
            canary_logical: None,
            group_logical: Some("Group"),
            canary_state: "READY",
            group_tags: &[("owner", "observability"), ("tier", "canaries")],
            outputs: &[
                ("GroupName", Expect::GroupName),
                ("GroupId", Expect::GroupId),
            ],
        },
        // Both types in one body, in a third Region, with the canary's name GENERATED rather
        // than declared, the canary asked to START after creation, the group untagged, and the
        // dotted attribute of the canary's code published as well.
        Row {
            case: "a generated-name started canary beside an untagged group",
            region: "ap-northeast-1",
            template: json!({
                "Resources": {
                    "Bucket": { "Type": "AWS::S3::Bucket" },
                    "Role": execution_role(),
                    "Watcher": canary(None, true),
                    "Fleet": {
                        "Type": "AWS::Synthetics::Group",
                        "Properties": { "Name": "cfn-syn-fleet" },
                    },
                },
                "Outputs": {
                    "CanaryName": { "Value": { "Ref": "Watcher" } },
                    "CanaryId": { "Value": { "Fn::GetAtt": ["Watcher", "Id"] } },
                    "CanaryState": { "Value": { "Fn::GetAtt": ["Watcher", "State"] } },
                    "CanaryScript": {
                        "Value": { "Fn::GetAtt": ["Watcher", "Code.SourceLocationArn"] },
                    },
                    "GroupName": { "Value": { "Fn::Sub": "${Fleet}" } },
                    "GroupId": { "Value": { "Fn::GetAtt": ["Fleet", "Id"] } },
                },
            })
            .to_string(),
            canary_logical: Some("Watcher"),
            group_logical: Some("Fleet"),
            canary_state: "RUNNING",
            group_tags: &[],
            outputs: &[
                ("CanaryName", Expect::CanaryName),
                ("CanaryId", Expect::CanaryId),
                ("CanaryState", Expect::CanaryState),
                ("CanaryScript", Expect::CanarySourceLocation),
                ("GroupName", Expect::GroupName),
                ("GroupId", Expect::GroupId),
            ],
        },
        // The YAML spelling with short-form intrinsics: a group whose name CloudFormation
        // generates, which the naming rules fit to that member's own 64-character bound.
        Row {
            case: "the YAML spelling, a generated group name",
            region: "us-east-1",
            template: "\
Resources:
  Collection:
    Type: AWS::Synthetics::Group
    Properties:
      Tags:
        - Key: team
          Value: sre
Outputs:
  GroupName:
    Value: !Ref Collection
  GroupId:
    Value: !GetAtt Collection.Id
"
            .to_string(),
            canary_logical: None,
            group_logical: Some("Collection"),
            canary_state: "READY",
            group_tags: &[("team", "sre")],
            outputs: &[
                ("GroupName", Expect::GroupName),
                ("GroupId", Expect::GroupId),
            ],
        },
    ]
}

/// Every declared output of a settled stack carries a resolved value, each value is the one
/// Synthetics itself answers for the resource, and both resources are readable through that
/// service's own API — then gone from it once the stack is deleted.
#[tokio::test]
async fn a_deployed_synthetics_estate_is_readable_in_synthetics() {
    for (index, row) in rows().into_iter().enumerate() {
        let router = build_router();
        let case = row.case;
        let region = row.region;
        let stack_name = format!("cfn-synthetics-estate-{index}");

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName".to_string(), stack_name.clone()),
                ("TemplateBody".to_string(), row.template.clone()),
                // A body that declares an `AWS::IAM::Role` is only deployed by a caller who
                // acknowledged it, which is what this capability is.
                (
                    "Capabilities.member.1".to_string(),
                    "CAPABILITY_IAM".to_string(),
                ),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let (stack_status, described) = settled_stack(&router, region, &stack_name).await;
        assert_eq!(
            stack_status, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {described}"
        );

        // The physical id of each declared resource, which is the name the owning service was
        // asked to create it under and the handle every call on it takes.
        let (status, listed) = on_stack(&router, region, "ListStackResources", &stack_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListStackResources, got {status} with body \
             {listed}"
        );
        let physical = physical_ids_of(&listed);

        // Each resource read back through the service that OWNS it, by that name.
        let canary = match row.canary_logical {
            None => Value::Null,
            Some(logical) => {
                let name = physical.get(logical).cloned().unwrap_or_else(|| {
                    panic!("case {case:?}: no physical id for {logical} in {listed}")
                });
                let (status, canary) = get_canary(&router, region, &name).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected GetCanary({name}) to answer 200 for a canary a \
                     CREATE_COMPLETE stack created, got {status} with {canary}"
                );
                let reported = reading(&canary, Expect::CanaryState);
                assert_eq!(
                    reported, row.canary_state,
                    "case {case:?}: expected Synthetics to report the canary {}, got {reported:?}",
                    row.canary_state
                );
                // The canary that service holds is configured as the template DECLARED it:
                // every property the declaration states is answered by its own read, so a
                // deploy-then-use client reads back what it asked for.
                let bucket = physical.get("Bucket").cloned().unwrap_or_default();
                let role = physical.get("Role").cloned().unwrap_or_default();
                for (member, expected) in [
                    ("ArtifactS3Location", format!("s3://{bucket}")),
                    ("RuntimeVersion", RUNTIME_VERSION.to_string()),
                    ("ProvisionedResourceCleanup", CANARY_CLEANUP.to_string()),
                    (
                        "ExecutionRoleArn",
                        format!("arn:aws:iam::{ACCOUNT}:role/{role}"),
                    ),
                ] {
                    let answered = canary
                        .get(member)
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    assert_eq!(
                        answered, expected,
                        "case {case:?}: expected GetCanary to answer {member} = {expected:?} as \
                         the template declared it, got {answered:?} in {canary}"
                    );
                }
                let handler = canary
                    .get("Code")
                    .and_then(|code| code.get("Handler"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert_eq!(
                    handler, CANARY_HANDLER,
                    "case {case:?}: expected GetCanary to answer the declared handler, got \
                     {handler:?} in {canary}"
                );
                let expression = canary
                    .get("Schedule")
                    .and_then(|schedule| schedule.get("Expression"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert_eq!(
                    expression, CANARY_SCHEDULE,
                    "case {case:?}: expected GetCanary to answer the declared schedule, got \
                     {expression:?} in {canary}"
                );
                // And it carries exactly the tags a client can see the stack asked for: this
                // type's registry schema takes none of CloudFormation's own system tags, so
                // nothing in the reserved namespace is recorded on it.
                let held = tags_of(&canary);
                assert!(
                    held.keys().all(|key| !key.starts_with(RESERVED_TAG_PREFIX)),
                    "case {case:?}: expected no tag in the reserved {RESERVED_TAG_PREFIX:?} \
                     namespace on the canary, got {held:?}"
                );
                canary
            }
        };
        let group = match row.group_logical {
            None => Value::Null,
            Some(logical) => {
                let name = physical.get(logical).cloned().unwrap_or_else(|| {
                    panic!("case {case:?}: no physical id for {logical} in {listed}")
                });
                let (status, group) = get_group(&router, region, &name).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected GetGroup({name}) to answer 200 for a group a \
                     CREATE_COMPLETE stack created, got {status} with {group}"
                );
                let arn = group
                    .get("Arn")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let expected_prefix = format!("arn:aws:{SYNTHETICS}:{region}:{ACCOUNT}:group:");
                assert!(
                    arn.starts_with(&expected_prefix),
                    "case {case:?}: expected the group's ARN to be one of {expected_prefix:?}, \
                     got {arn:?}"
                );
                // The declaration's own tags reach the group the stack created, and nothing
                // else does: this type's registry schema takes none of CloudFormation's own
                // system tags.
                let held = tags_of(&group);
                let declared: BTreeMap<String, String> = row
                    .group_tags
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect();
                assert_eq!(
                    held, declared,
                    "case {case:?}: expected the group to carry the declared tags alone, got \
                     {held:?}"
                );
                // And it is one the account's own listing reports.
                let listed_groups = listed_groups(&router, region, None).await;
                assert!(
                    listed_groups.contains_key(&name),
                    "case {case:?}: expected ListGroups to report {name:?}, got {listed_groups:?}"
                );
                group
            }
        };

        // THE DEFECT: every declared output is reported with BOTH its key and a resolved
        // value, and the value is the one the owning service answers.
        let outputs = outputs_of(&described);
        for (key, expect) in row.outputs {
            let value = outputs.get(*key).cloned().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected output {key:?} to carry an OutputValue, the stack \
                     reported {outputs:?} out of {described}"
                )
            });
            assert!(
                !value.is_empty(),
                "case {case:?}: expected output {key:?} to carry a non-empty OutputValue, got \
                 {value:?}"
            );
            match expect {
                Expect::RoleArn => assert!(
                    value.starts_with(&format!("arn:aws:iam::{ACCOUNT}:role/")),
                    "case {case:?}: expected output {key:?} to be an IAM role ARN, got {value:?}"
                ),
                Expect::GroupName | Expect::GroupId => {
                    let reported = reading(&group, *expect);
                    assert_eq!(
                        value, reported,
                        "case {case:?}: expected output {key:?} to be the group's {expect:?} as \
                         Synthetics reports it ({reported:?}), got {value:?}"
                    );
                }
                _ => {
                    let reported = reading(&canary, *expect);
                    assert_eq!(
                        value, reported,
                        "case {case:?}: expected output {key:?} to be the canary's {expect:?} as \
                         Synthetics reports it ({reported:?}), got {value:?}"
                    );
                }
            }
        }

        // And the converse: a deleted stack leaves neither resource behind.
        let (status, body) = on_stack(&router, region, "DeleteStack", &stack_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        deleted_stack(&router, region, &stack_name).await;
        if let Some(logical) = row.canary_logical {
            let name = physical.get(logical).cloned().unwrap_or_default();
            let (status, answered) = get_canary(&router, region, &name).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected GetCanary({name}) to answer 404 once the stack is \
                 deleted, got {status} with {answered}"
            );
        }
        if let Some(logical) = row.group_logical {
            let name = physical.get(logical).cloned().unwrap_or_default();
            let (status, answered) = get_group(&router, region, &name).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected GetGroup({name}) to answer 404 once the stack is \
                 deleted, got {status} with {answered}"
            );
            let remaining = listed_groups(&router, region, None).await;
            assert!(
                !remaining.contains_key(&name),
                "case {case:?}: expected ListGroups to stop reporting {name:?}, got {remaining:?}"
            );
        }
    }
}

/// One reading of an answered `Canary` or `Group`, as the output that publishes it must carry
/// it. A reading the answer does not carry is the empty string, which the caller's own
/// non-empty assertion then reports.
fn reading(answered: &Value, expect: Expect) -> String {
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match expect {
        Expect::CanaryName | Expect::GroupName => text(answered.get("Name")),
        Expect::CanaryId | Expect::GroupId => text(answered.get("Id")),
        Expect::CanaryState => text(
            answered
                .get("Status")
                .and_then(|status| status.get("State")),
        ),
        Expect::CanarySourceLocation => text(
            answered
                .get("Code")
                .and_then(|code| code.get("SourceLocationArn")),
        ),
        Expect::RoleArn => text(answered.get("Arn")),
    }
}

/// An answered `Canary`'s or `Group`'s `Tags` map, as the key-to-value map a client reads it
/// as.
fn tags_of(resource: &Value) -> BTreeMap<String, String> {
    resource
        .get("Tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A second stack asking for a group name the first stack's group already holds does not
/// complete, and the group the first stack created is left exactly as it was.
///
/// "The names for all groups in your account, across all Regions, must be unique"
/// (`CreateGroupRequest$Name`), so the name is a resource identity CloudFormation cannot take
/// twice — which is what makes the first stack's group safe from the second stack's deployment.
#[tokio::test]
async fn a_second_stack_cannot_take_a_group_name_the_first_one_holds() {
    let router = build_router();
    let region = "us-west-2";
    let group_name = "cfn-syn-duplicate-group";
    let template = json!({
        "Resources": {
            "Group": {
                "Type": "AWS::Synthetics::Group",
                "Properties": {
                    "Name": group_name,
                    "Tags": [{ "Key": "original", "Value": "first" }],
                },
            },
        },
        "Outputs": { "GroupId": { "Value": { "Fn::GetAtt": ["Group", "Id"] } } },
    })
    .to_string();

    for (stack, expected) in [("dupgrp-first", "CREATE_COMPLETE"), ("dupgrp-second", "")] {
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName".to_string(), stack.to_string()),
                ("TemplateBody".to_string(), template.clone()),
            ],
        )
        .await;
        if status != 200 {
            // The second stack may be refused outright rather than rolled back; either way it
            // must not have taken the name, which the read below is what establishes.
            assert!(
                expected.is_empty(),
                "case {stack:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
            );
            continue;
        }
        let (stack_status, described) = settled_stack(&router, region, stack).await;
        if expected.is_empty() {
            assert_ne!(
                stack_status, "CREATE_COMPLETE",
                "case {stack:?}: expected the second stack NOT to complete, it did: {described}"
            );
        } else {
            assert_eq!(
                stack_status, expected,
                "case {stack:?}: expected {expected}, got {described}"
            );
        }
    }

    // The original group is still there, with the identity and the tags the first stack gave
    // it, and it is still the only group of that name the account holds.
    let (status, group) = get_group(&router, region, group_name).await;
    assert_eq!(
        status, 200,
        "expected the first stack's group to survive the second stack, got {status} with {group}"
    );
    let held = tags_of(&group);
    assert_eq!(
        held.get("original").map(String::as_str),
        Some("first"),
        "expected the first stack's own tag on the surviving group, got {held:?}"
    );
    let listed = listed_groups(&router, region, None).await;
    assert!(
        listed.contains_key(group_name),
        "expected ListGroups to report the surviving group, got {listed:?}"
    );
}

/// `ListGroups` pages over the account's groups bounded by `MaxResults`, reports each group
/// exactly once across its pages, issues a token only while entries remain, and refuses a token
/// it never issued.
///
/// The page sizes span the member's own `@range` — its minimum, a size inside it and one at the
/// maximum, which is also the documented default used when the parameter is omitted — so the
/// rule is asserted at each published bound rather than at one convenient size.
#[tokio::test]
async fn list_groups_pages_the_account_bounded_by_max_results() {
    let router = build_router();
    let region = "eu-west-1";
    let names: Vec<String> = (0..7).map(|index| format!("paged-group-{index}")).collect();
    for name in &names {
        let (status, answered) = synthetics(
            &router,
            region,
            "POST",
            "/group",
            Some(&json!({ "Name": name })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateGroup({name}) must answer 200, got {status} with {answered}"
        );
    }

    // `MaxGroupResults` is `@range(min: 1, max: 20)` and the member documents 20 as the
    // default when the parameter is omitted (`ListGroupsRequest$MaxResults`).
    for max_results in [Some(1), Some(3), Some(20), None] {
        let listed = listed_groups(&router, region, max_results).await;
        let found: Vec<&String> = listed.keys().collect();
        let expected: Vec<&String> = names.iter().collect();
        assert_eq!(
            found, expected,
            "case {max_results:?}: expected every group once, in name order, got {found:?}"
        );
        for name in &names {
            let summary = &listed[name];
            let arn = summary.get("Arn").and_then(Value::as_str).unwrap_or_default();
            let prefix = format!("arn:aws:{SYNTHETICS}:{region}:{ACCOUNT}:group:");
            assert!(
                arn.starts_with(&prefix),
                "case {max_results:?}: expected {name:?} to be summarised with an ARN of \
                 {prefix:?}, got {arn:?}"
            );
            assert!(
                summary
                    .get("Id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty()),
                "case {max_results:?}: expected {name:?} to be summarised with an Id, got \
                 {summary}"
            );
        }
    }

    // A token this operation never ISSUED is a bad request, not an empty page: a client that
    // forged one, or replayed one another paged operation issued, is told so rather than
    // silently losing the rest of the listing. (A token carrying a group NAME this listing
    // could have reached is not forged: the key form resumes at the first entry at or after
    // that name, which is what keeps a page boundary exact across inserts and deletes.)
    for forged in ["not-a-token", "ag#paged-group-0", "ix#9999"] {
        let (status, answered) = synthetics(
            &router,
            region,
            "POST",
            "/groups",
            Some(&json!({ "NextToken": forged })),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {forged:?}: expected HTTP 400 for a token ListGroups never issued, got {status} \
             with {answered}"
        );
    }
}

/// RULE: **looking at a stack that is coming up cannot change whether it comes up.** Reading a
/// deployment is what materialises the progress the clock owes it, so the readiness of one
/// resource is asked of its owning service once per reader as well as once per pass of the
/// emulator's own carrier — and a post-create call a provider makes for a resource (here the
/// `StartCanary` that `StartCanaryAfterCreation` asks for, which Synthetics refuses for a canary
/// that is not resting) must therefore be judged on the state that service reports, not on one
/// call's refusal. However many readers watch it, the stack reaches `CREATE_COMPLETE` and
/// Synthetics holds the canary `RUNNING`.
///
/// The rows differ along what the rule generalises over: how many readers look at once (one,
/// which is the emulator's carrier alone against a single poller, and then four and twelve, which
/// put several probes of the same wait in flight at the same instant) and whether the canary's
/// name is DECLARED or generated by CloudFormation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readers_watching_a_started_canary_stack_cannot_fail_its_creation() {
    // (case, the declared name or None for a generated one, how many readers watch)
    let rows: &[(&str, Option<&str>, usize)] = &[
        ("one reader, a declared name", Some("cfn-syn-watched-one"), 1),
        ("four readers, a declared name", Some("cfn-syn-watched-few"), 4),
        ("four readers, a generated name", None, 4),
        ("twelve readers, a generated name", None, 12),
    ];

    for (index, (case, declared_name, readers)) in rows.iter().enumerate() {
        let router = Arc::new(build_router());
        let region = "us-east-2";
        let stack_name = format!("cfn-synthetics-watched-{index}");
        let template = json!({
            "Resources": {
                "Bucket": { "Type": "AWS::S3::Bucket" },
                "Role": execution_role(),
                "Watcher": canary(*declared_name, true),
            },
            "Outputs": { "CanaryName": { "Value": { "Ref": "Watcher" } } },
        })
        .to_string();

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName".to_string(), stack_name.clone()),
                ("TemplateBody".to_string(), template),
                (
                    "Capabilities.member.1".to_string(),
                    "CAPABILITY_IAM".to_string(),
                ),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        // Every reader watches the same stack at the same time, each one waiting for the
        // CONDITION — the stack out of its `_IN_PROGRESS` statuses — exactly as a single
        // reader does.
        let mut watching = Vec::with_capacity(*readers);
        for _ in 0..*readers {
            let router = Arc::clone(&router);
            let stack_name = stack_name.clone();
            watching.push(tokio::spawn(async move {
                settled_stack(&router, region, &stack_name).await
            }));
        }
        let mut reached = Vec::with_capacity(*readers);
        for reader in watching {
            reached.push(reader.await.expect("the reader task finishes"));
        }

        // No reader sees anything but the completed creation: a refusal the concurrency
        // produced would have rolled the stack back for all of them.
        for (reader, (stack_status, described)) in reached.iter().enumerate() {
            assert_eq!(
                stack_status, "CREATE_COMPLETE",
                "case {case:?}: reader {reader} of {readers} expected the stack to reach \
                 CREATE_COMPLETE, got {described}"
            );
        }

        // The canary really is up in the service that owns it, in the state the declaration's
        // `StartCanaryAfterCreation` asked for.
        let (status, listed) = on_stack(&router, region, "ListStackResources", &stack_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListStackResources, got {status} with body \
             {listed}"
        );
        let physical = physical_ids_of(&listed);
        let name = physical
            .get("Watcher")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: no physical id for Watcher in {listed}"));
        if let Some(wanted) = declared_name {
            assert_eq!(
                &name, wanted,
                "case {case:?}: expected the declared name as the physical id, got {name:?}"
            );
        }
        let (status, canary) = get_canary(&router, region, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetCanary({name}) to answer 200, got {status} with {canary}"
        );
        let reported = reading(&canary, Expect::CanaryState);
        assert_eq!(
            reported, "RUNNING",
            "case {case:?}: expected Synthetics to report the canary RUNNING, got {reported:?}"
        );
    }
}
