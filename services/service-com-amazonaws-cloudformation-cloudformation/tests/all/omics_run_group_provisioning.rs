// SPDX-License-Identifier: CC0-1.0

//! The AWS HealthOmics run group a stack declares, end to end: the group exists in that service
//! itself, under the id it minted, a changed declaration reaches it in place, deleting the stack
//! takes it away — and a declaration that service REFUSES fails the resource with its own
//! refusal and rolls the stack back.
//!
//! RULE: a resource type AWS publishes is one a template may declare, and a declaration of it is
//! DEPLOYED by calling the service that owns the type — so the handle the stack publishes
//! (`Ref`) resolves in that service, the values the type publishes are the ones that service
//! reported, and what that service refuses is a FAILED RESOURCE rather than the
//! `Template format error: Unrecognized resource types` a type CloudFormation does not know is
//! refused with.
//!
//! The rows of the deploy table differ along what the rule generalises over: WHICH of the four
//! caps the declaration states (all four, three of them, none at all), where each cap sits
//! inside the bound its own member publishes (the minimum, a value between, the maximum), which
//! published return value the output reads (`Ref`, `Fn::GetAtt Arn`, `Id`, `CreationTime`),
//! whether the declaration carries the type's own `Tags`, the template spelling (JSON with
//! long-form intrinsics, YAML with the short-form tags), and how many groups one stack declares.
//!
//! The refusal rows differ along WHICH cap is stated outside the range its member publishes, and
//! on which side of that range — each refused by the owning service's own validation, quoted on
//! the resource that failed.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs` builds —
//! the CloudFormation calls over its awsQuery wire, the AWS HealthOmics calls over that service's
//! own `restJson1` wire — so what is asserted is what a client that deploys the template and then
//! calls AWS HealthOmics observes.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, router, settled_stack_status, stack_event_reasons, REGION,
    SETTLE_DEADLINE, SETTLE_POLL_INTERVAL,
};
use crate::stack_lifecycle::{describe_stack, form_encode, output_value};

/// The resource type under test.
const RUN_GROUP: &str = "AWS::Omics::RunGroup";

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no row of either table may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The key a stack of this suite carries its own tag under, which CloudFormation propagates to
/// every resource it creates.
const STACK_TAG_KEY: &str = "sim2real";

/// The bounds every cap of a run group is stated inside: `maxCpus`, `maxRuns`, `maxDuration` and
/// `maxGpus` are each an `Integer` with `@range(min: 1, max: 100000)`
/// (`smithy_query(query="operation", operation="CreateRunGroup",
/// model_path="services/service-com-amazonaws-omics-omics/smithy-model/\
/// com-amazonaws-omics-omics.json")`).
const MIN_CAP: i64 = 1;
const MAX_CAP: i64 = 100_000;

/// The error code AWS HealthOmics answers for a run group it does not hold, and the status that
/// error carries (the modelled 404 of `GetRunGroup`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// One AWS HealthOmics call over the `restJson1` wire its model declares, on the method and URI
/// that operation's own `@http` binding names, signed for `omics` — that model's own `sigv4Name`
/// — in the Region the stack's resources live in.
async fn omics(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://omics.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("omics.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/omics/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed AWS HealthOmics request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// That service's own read of one run group, by the id it minted.
async fn get_run_group(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    omics(router, "GET", &format!("/runGroup/{id}"), None).await
}

/// The tags that service holds on one run group, by the group's own ARN — the `@httpLabel` of
/// `GET /tags/{resourceArn}`, escaped as a single path segment the way an SDK sends a
/// non-greedy label.
async fn list_tags(router: &MultiServiceRouter, arn: &str) -> BTreeMap<String, String> {
    let (status, answered) =
        omics(router, "GET", &format!("/tags/{}", form_encode(arn)), None).await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from ListTagsForResource for {arn}, got {status} with {answered}"
    );
    answered
        .get("tags")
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

/// Every run group that service lists, which is what says a group the stack claims to have
/// created is one a client's own listing finds.
async fn list_run_groups(router: &MultiServiceRouter) -> Vec<Value> {
    let (_, answered) = omics(router, "GET", "/runGroup", None).await;
    answered
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Submit `template` as `stack_name`, carrying the stack's own tag, and answer the `CreateStack`
/// body: a type AWS publishes is ADMITTED, so this never sees the template-format refusal.
async fn submitted(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = create_stack(
        router,
        stack_name,
        template,
        &[
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got \
         {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — an {RUN_GROUP} is a type a template \
         may declare — got {status} with body {body}"
    );
    body
}

/// Deploy `template` as `stack_name` and answer the `DescribeStacks` body of the COMPLETED
/// stack, quoting the stack's own failure reasons when the create did not complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    submitted(router, case, stack_name, template).await;
    let reached = settled_stack_status(case, router, REGION, stack_name).await;
    assert_eq!(
        reached, "CREATE_COMPLETE",
        "case {case:?}: expected the create to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(router, REGION, stack_name).await
    );
    let (status, described) = describe_stack(router, stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}"
    );
    described
}

/// Whether `id` has the form a `RunGroupId` publishes (`^[0-9]+$`, `@length 1..18`), which is
/// what a client hands every run-group call as its URI label.
fn is_a_run_group_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 18 && id.chars().all(|c| c.is_ascii_digit())
}

/// Whether `arn` has the form a `RunGroupArn` publishes: an ARN in this Region's `omics`
/// namespace whose resource path is `runGroup/<id>`.
fn is_a_run_group_arn(arn: &str, id: &str) -> bool {
    arn.starts_with("arn:")
        && arn.contains(&format!(":omics:{REGION}:"))
        && arn.ends_with(&format!(":runGroup/{id}"))
}

/// The number a reported cap carries, where the group reports one.
fn reported_cap(group: &Value, member: &str) -> Option<i64> {
    group.get(member).and_then(Value::as_i64)
}

/// What one row expects of one run group the stack declares.
struct Declared {
    /// The output key whose value is what `Ref` returned — the group's id.
    ref_output: &'static str,
    /// The output keys reading the three attributes the type publishes, where the row reads them.
    arn_output: Option<&'static str>,
    id_output: Option<&'static str>,
    creation_time_output: Option<&'static str>,
    /// The name the declaration states.
    name: &'static str,
    /// The four caps, each stated or left out.
    max_cpus: Option<i64>,
    max_duration: Option<i64>,
    max_gpus: Option<i64>,
    max_runs: Option<i64>,
    /// The type's own `Tags` the declaration states, which the group must carry beside the
    /// stack's own propagated tag.
    tags: &'static [(&'static str, &'static str)],
}

/// One row: a template and the groups it declares.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    declared: Vec<Declared>,
}

fn rows() -> Vec<Row> {
    vec![
        // Every cap at the published MINIMUM, every return value read back, with the type's own
        // tags, in JSON with long-form intrinsics.
        Row {
            case: "every cap at the published minimum, every return value read back",
            stack_name: "omics-run-group-minimum",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Group": {
                        "Type": RUN_GROUP,
                        "Properties": {
                            "Name": "minimum-group",
                            "MaxCpus": MIN_CAP,
                            "MaxDuration": MIN_CAP,
                            "MaxGpus": MIN_CAP,
                            "MaxRuns": MIN_CAP,
                            "Tags": {"tier": "gold"},
                        }
                    }
                },
                "Outputs": {
                    "GroupRef": {"Value": {"Ref": "Group"}},
                    "GroupArn": {"Value": {"Fn::GetAtt": ["Group", "Arn"]}},
                    "GroupId": {"Value": {"Fn::GetAtt": ["Group", "Id"]}},
                    "GroupCreated": {"Value": {"Fn::GetAtt": ["Group", "CreationTime"]}}
                }
            })
            .to_string(),
            declared: vec![Declared {
                ref_output: "GroupRef",
                arn_output: Some("GroupArn"),
                id_output: Some("GroupId"),
                creation_time_output: Some("GroupCreated"),
                name: "minimum-group",
                max_cpus: Some(MIN_CAP),
                max_duration: Some(MIN_CAP),
                max_gpus: Some(MIN_CAP),
                max_runs: Some(MIN_CAP),
                tags: &[("tier", "gold")],
            }],
        },
        // THREE of the four caps, at values between the bounds, with the id and the ARN
        // published and no tags of the declaration's own.
        Row {
            case: "three caps between the bounds, the id and the ARN published",
            stack_name: "omics-run-group-three-caps",
            template: json!({
                "Resources": {
                    "Group": {
                        "Type": RUN_GROUP,
                        "Properties": {
                            "Name": "three-cap-group",
                            "MaxCpus": 5,
                            "MaxDuration": 60,
                            "MaxRuns": 2,
                        }
                    }
                },
                "Outputs": {
                    "GroupRef": {"Value": {"Ref": "Group"}},
                    "GroupArn": {"Value": {"Fn::GetAtt": ["Group", "Arn"]}},
                    "GroupId": {"Value": {"Fn::GetAtt": ["Group", "Id"]}}
                }
            })
            .to_string(),
            declared: vec![Declared {
                ref_output: "GroupRef",
                arn_output: Some("GroupArn"),
                id_output: Some("GroupId"),
                creation_time_output: None,
                name: "three-cap-group",
                max_cpus: Some(5),
                max_duration: Some(60),
                max_gpus: None,
                max_runs: Some(2),
                tags: &[],
            }],
        },
        // Every cap at the published MAXIMUM — the other end of the same bound — in YAML with
        // short-form intrinsics.
        Row {
            case: "every cap at the published maximum, YAML with short-form intrinsics",
            stack_name: "omics-run-group-maximum",
            template: format!(
                "\
Resources:
  Group:
    Type: {RUN_GROUP}
    Properties:
      Name: maximum-group
      MaxCpus: {MAX_CAP}
      MaxDuration: {MAX_CAP}
      MaxGpus: {MAX_CAP}
      MaxRuns: {MAX_CAP}
Outputs:
  GroupRef:
    Value: !Ref Group
  GroupArn:
    Value: !GetAtt Group.Arn
"
            ),
            declared: vec![Declared {
                ref_output: "GroupRef",
                arn_output: Some("GroupArn"),
                id_output: None,
                creation_time_output: None,
                name: "maximum-group",
                max_cpus: Some(MAX_CAP),
                max_duration: Some(MAX_CAP),
                max_gpus: Some(MAX_CAP),
                max_runs: Some(MAX_CAP),
                tags: &[],
            }],
        },
        // TWO groups in one stack: one that caps nothing at all — every cap is optional, and a
        // group that states none caps that resource not at all — beside one that caps only runs.
        Row {
            case: "two groups in one stack, one capping nothing and one capping only runs",
            stack_name: "omics-run-group-pair",
            template: json!({
                "Resources": {
                    "Uncapped": {
                        "Type": RUN_GROUP,
                        "Properties": {"Name": "uncapped-group"}
                    },
                    "RunsOnly": {
                        "Type": RUN_GROUP,
                        "Properties": {"Name": "runs-only-group", "MaxRuns": 7}
                    }
                },
                "Outputs": {
                    "UncappedRef": {"Value": {"Ref": "Uncapped"}},
                    "UncappedArn": {"Value": {"Fn::GetAtt": ["Uncapped", "Arn"]}},
                    "RunsOnlyRef": {"Value": {"Ref": "RunsOnly"}},
                    "RunsOnlyArn": {"Value": {"Fn::GetAtt": ["RunsOnly", "Arn"]}}
                }
            })
            .to_string(),
            declared: vec![
                Declared {
                    ref_output: "UncappedRef",
                    arn_output: Some("UncappedArn"),
                    id_output: None,
                    creation_time_output: None,
                    name: "uncapped-group",
                    max_cpus: None,
                    max_duration: None,
                    max_gpus: None,
                    max_runs: None,
                    tags: &[],
                },
                Declared {
                    ref_output: "RunsOnlyRef",
                    arn_output: Some("RunsOnlyArn"),
                    id_output: None,
                    creation_time_output: None,
                    name: "runs-only-group",
                    max_cpus: None,
                    max_duration: None,
                    max_gpus: None,
                    max_runs: Some(7),
                    tags: &[],
                },
            ],
        },
    ]
}

#[tokio::test]
async fn a_declared_run_group_is_created_in_aws_healthomics_and_published_by_the_stack() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let described = deployed(&router, case, row.stack_name, &row.template).await;

        for declared in &row.declared {
            let id = output_value(&described, declared.ref_output).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the output {:?} to carry what Ref returned, got \
                     {described}",
                    declared.ref_output
                )
            });
            assert!(
                is_a_run_group_id(&id),
                "case {case:?}: expected Ref to publish the id AWS HealthOmics minted, got {id:?}"
            );
            if let Some(key) = declared.id_output {
                assert_eq!(
                    output_value(&described, key).as_deref(),
                    Some(id.as_str()),
                    "case {case:?}: expected the published Id to be the id Ref returned, got \
                     {described}"
                );
            }

            // The group the stack claims to have created is a group AWS HealthOmics holds, under
            // the id the stack published, reporting exactly what the declaration asked for.
            let (status, group) = get_run_group(&router, &id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected AWS HealthOmics to report the run group the stack \
                 created under {id:?}, got {status} with {group}"
            );
            assert_eq!(
                group.get("name").and_then(Value::as_str),
                Some(declared.name),
                "case {case:?}: expected the declared name, got {group}"
            );
            for (member_name, expected) in [
                ("maxCpus", declared.max_cpus),
                ("maxDuration", declared.max_duration),
                ("maxGpus", declared.max_gpus),
                ("maxRuns", declared.max_runs),
            ] {
                assert_eq!(
                    reported_cap(&group, member_name), expected,
                    "case {case:?}: expected {member_name} to be {expected:?}, got {group}"
                );
            }

            let arn = group
                .get("arn")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: no arn in {group}"))
                .to_string();
            assert!(
                is_a_run_group_arn(&arn, &id),
                "case {case:?}: expected a run group ARN around {id:?}, got {arn:?}"
            );
            if let Some(key) = declared.arn_output {
                assert_eq!(
                    output_value(&described, key).as_deref(),
                    Some(arn.as_str()),
                    "case {case:?}: expected the published Arn to be the one that service \
                     reports, got {described}"
                );
            }
            if let Some(key) = declared.creation_time_output {
                assert_eq!(
                    output_value(&described, key).as_deref(),
                    group.get("creationTime").and_then(Value::as_str),
                    "case {case:?}: expected the published CreationTime to be the instant that \
                     service recorded, got {described}"
                );
            }

            // The group is in that service's own listing, so a client that never saw the stack
            // finds it.
            let listed = list_run_groups(&router).await;
            assert!(
                listed
                    .iter()
                    .any(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str())),
                "case {case:?}: expected AWS HealthOmics to list the run group {id:?}, got \
                 {listed:?}"
            );

            // The tags are the declaration's own beside the stack's, which CloudFormation
            // propagates to every resource it creates.
            let held = list_tags(&router, &arn).await;
            for (key, value) in declared.tags {
                assert_eq!(
                    held.get(*key).map(String::as_str),
                    Some(*value),
                    "case {case:?}: expected the declared tag {key:?}={value:?}, got {held:?}"
                );
            }
            assert_eq!(
                held.get(STACK_TAG_KEY).map(String::as_str),
                Some(row.stack_name),
                "case {case:?}: expected the stack's own tag on the group, got {held:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_changed_declaration_reaches_the_run_group_in_place() {
    let router = router();
    let case = "a renamed group with every cap raised";
    let stack_name = "omics-run-group-updated";
    let template = |name: &str, cap: i64, tag: &str| {
        json!({
            "Resources": {
                "Group": {
                    "Type": RUN_GROUP,
                    "Properties": {
                        "Name": name,
                        "MaxCpus": cap,
                        "MaxDuration": cap,
                        "MaxGpus": cap,
                        "MaxRuns": cap,
                        "Tags": {"phase": tag},
                    }
                }
            },
            "Outputs": {"GroupRef": {"Value": {"Ref": "Group"}}}
        })
        .to_string()
    };

    let described = deployed(
        &router,
        case,
        stack_name,
        &template("before-group", 4, "before"),
    )
    .await;
    let id = output_value(&described, "GroupRef")
        .unwrap_or_else(|| panic!("case {case:?}: no GroupRef output in {described}"));

    let changed = template("after-group", 9, "after");
    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack_name),
            member("TemplateBody", &changed),
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with {body}"
    );
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "UPDATE_COMPLETE",
        "case {case:?}: expected the update to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );

    // `UpdateRunGroup` takes the group's id together with a new name and every cap, so the
    // change reaches the group that exists rather than replacing it: the published id is the
    // same one.
    let (_, described) = describe_stack(&router, stack_name).await;
    assert_eq!(
        output_value(&described, "GroupRef").as_deref(),
        Some(id.as_str()),
        "case {case:?}: expected the same group to be reconfigured rather than replaced, got \
         {described}"
    );
    let (status, group) = get_run_group(&router, &id).await;
    assert_eq!(
        (
            status,
            group.get("name").and_then(Value::as_str),
            reported_cap(&group, "maxCpus"),
            reported_cap(&group, "maxRuns"),
            reported_cap(&group, "maxDuration"),
            reported_cap(&group, "maxGpus"),
        ),
        (
            200,
            Some("after-group"),
            Some(9),
            Some(9),
            Some(9),
            Some(9)
        ),
        "case {case:?}: expected the changed declaration to reach the group, got {status} with \
         {group}"
    );

    // And the tag set the deployment now gives the group is the one it carries: the key whose
    // value changed is re-valued rather than left as it was.
    let arn = group
        .get("arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: no arn in {group}"))
        .to_string();
    let held = list_tags(&router, &arn).await;
    assert_eq!(
        held.get("phase").map(String::as_str),
        Some("after"),
        "case {case:?}: expected the re-valued tag, got {held:?}"
    );
}

#[tokio::test]
async fn deleting_the_stack_takes_the_run_group_away() {
    let router = router();
    let case = "the stack's own group is released with the stack";
    let stack_name = "omics-run-group-released";
    let template = json!({
        "Resources": {
            "Group": {
                "Type": RUN_GROUP,
                "Properties": {"Name": "released-group", "MaxRuns": 2}
            }
        },
        "Outputs": {"GroupRef": {"Value": {"Ref": "Group"}}}
    })
    .to_string();

    let described = deployed(&router, case, stack_name, &template).await;
    let id = output_value(&described, "GroupRef")
        .unwrap_or_else(|| panic!("case {case:?}: no GroupRef output in {described}"));

    let (status, body) = call(
        &router,
        "DeleteStack",
        &[member("StackName", stack_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with {body}"
    );

    // ...and the group goes with the stack, answered by that service's own not-found refusal for
    // the id the stack published. The removal is owed to the stack's own clock, so what is waited
    // for is the CONDITION rather than a span of wall clock, under a generous deadline.
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, answered) = get_run_group(&router, &id).await;
        if status == NOT_FOUND_STATUS {
            assert_eq!(
                answered.get("__type").and_then(Value::as_str),
                Some(RESOURCE_NOT_FOUND),
                "case {case:?}: expected that service's own not-found refusal for {id:?}, got \
                 {answered}"
            );
            assert_eq!(
                answered.get("message").and_then(Value::as_str),
                Some(format!("Run group {id} not found").as_str()),
                "case {case:?}: expected the service's own wording for a run group it does not \
                 hold, got {answered}"
            );
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the run group {id:?} to be released with the stack, it is \
             still held: {answered}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// One refusal row: a cap stated outside the range its member publishes, and the side of that
/// range it falls on.
struct Refused {
    case: &'static str,
    stack_name: &'static str,
    /// The property the declaration states the cap under, and the member that operation carries
    /// it as.
    property: &'static str,
    wire_member: &'static str,
    value: i64,
}

const REFUSED: &[Refused] = &[
    // One past the published maximum, which is inside no cap's range.
    Refused {
        case: "a cpu cap one past the published maximum",
        stack_name: "omics-run-group-over-max-cpus",
        property: "MaxCpus",
        wire_member: "maxCpus",
        value: MAX_CAP + 1,
    },
    // One BELOW the published minimum, the other side of the same range, on another cap — which
    // is what makes the row about the range rather than about one member.
    Refused {
        case: "a run cap one below the published minimum",
        stack_name: "omics-run-group-under-min-runs",
        property: "MaxRuns",
        wire_member: "maxRuns",
        value: MIN_CAP - 1,
    },
];

#[tokio::test]
async fn a_cap_outside_the_published_range_fails_the_resource_with_the_owning_services_refusal() {
    for row in REFUSED {
        let router = router();
        let case = row.case;
        let mut properties = serde_json::Map::new();
        properties.insert("Name".to_string(), json!("refused-group"));
        properties.insert(row.property.to_string(), json!(row.value));
        let template = json!({
            "Resources": {
                "Group": {
                    "Type": RUN_GROUP,
                    "Properties": Value::Object(properties),
                }
            },
            "Outputs": {"GroupRef": {"Value": {"Ref": "Group"}}}
        })
        .to_string();

        // What the OWNING service answers for exactly that create is what the failed resource has
        // to quote, so it is read from that service itself rather than written out here.
        let mut probe = serde_json::Map::new();
        probe.insert("name".to_string(), json!("refused-group"));
        probe.insert(row.wire_member.to_string(), json!(row.value));
        probe.insert("requestId".to_string(), json!("a-direct-probe"));
        let (status, refusal) =
            omics(&router, "POST", "/runGroup", Some(&Value::Object(probe))).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected AWS HealthOmics to refuse the cap itself, got {status} with \
             {refusal}"
        );
        let sentence = refusal
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: no message in {refusal}"))
            .to_string();

        submitted(&router, case, row.stack_name, &template).await;
        let reached = settled_stack_status(case, &router, REGION, row.stack_name).await;
        assert_eq!(
            reached, "ROLLBACK_COMPLETE",
            "case {case:?}: expected the failed create to be rolled back rather than publish an \
             identity AWS HealthOmics never minted, got {reached} with failure reasons {:?}",
            stack_event_reasons(&router, REGION, row.stack_name).await
        );
        let (_, described) = describe_stack(&router, row.stack_name).await;
        assert_eq!(
            output_value(&described, "GroupRef"),
            None,
            "case {case:?}: expected no output for a resource nothing created, got {described}"
        );

        // The failure is the OWNING service's own refusal, on the resource that failed — and
        // never a refusal of the template.
        let (_, events) = call(
            &router,
            "DescribeStackEvents",
            &[member("StackName", row.stack_name)],
        )
        .await;
        assert!(
            !events.contains(UNRECOGNIZED_TYPES) && !events.contains("VALIDATION_ERROR"),
            "case {case:?}: expected no template-format error for a type AWS publishes, got \
             {events}"
        );
        let reasons = stack_event_reasons(&router, REGION, row.stack_name).await;
        assert!(
            reasons.iter().any(|reason| reason.contains(&sentence)),
            "case {case:?}: expected a failure reason carrying {sentence:?}, got {reasons:?}"
        );

        // And nothing was left behind: AWS HealthOmics holds no group under the declared name.
        let listed = list_run_groups(&router).await;
        assert!(
            !listed
                .iter()
                .any(|group| group.get("name").and_then(Value::as_str) == Some("refused-group")),
            "case {case:?}: expected the rolled-back group to be gone, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn the_published_type_is_recognised_while_a_neighbouring_name_is_not() {
    let router = router();
    // A type AWS publishes is admitted; a name in the same namespace that it does not publish is
    // refused with the template-format error, which is the restrictive half of the same rule.
    for (case, resource_type, recognised) in [
        ("the published run group type", RUN_GROUP, true),
        ("a name the namespace does not publish", "AWS::Omics::NotAThing", false),
        ("a near miss of the published type", "AWS::Omics::RunGroups", false),
    ] {
        let template = json!({
            "Resources": {
                "Group": {"Type": resource_type, "Properties": {"Name": "admission-group"}}
            }
        })
        .to_string();
        let (status, body) = call(
            &router,
            "ValidateTemplate",
            &[member("TemplateBody", &template)],
        )
        .await;
        if recognised {
            assert_eq!(
                (status, body.contains(UNRECOGNIZED_TYPES)),
                (200, false),
                "case {case:?}: expected {resource_type} to be recognised, got {status} with \
                 {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected {resource_type} to be refused, got {status} with {body}"
            );
            assert!(
                body.contains(&format!(
                    "Template format error: Unrecognized resource types: [{resource_type}]"
                )),
                "case {case:?}: expected the template-format refusal naming {resource_type}, got \
                 {body}"
            );
        }
    }
}
