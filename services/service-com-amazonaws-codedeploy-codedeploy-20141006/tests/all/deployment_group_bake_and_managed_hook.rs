// SPDX-License-Identifier: CC0-1.0

//! The bake time and the managed-hook configuration a deployment group reports,
//! driven over the wire.
//!
//! RULE under test: a read of a deployment group describes the group's WHOLE
//! configuration, the members the service supplies itself included, so every
//! `DeploymentGroupInfo` carries `bakeTime` as a number and `managedHookConfig`
//! as a structure whose `executionRoleArn` is a string — for a group with no
//! bake time and no managed-hook execution role, the minutes such a group bakes
//! for (`0`) and the fixed sentinel (`NONE`) CodeDeploy reports in place of a
//! role ARN. Both members are reported whatever the group was created with,
//! whatever an update changed, and identically by every operation that answers a
//! `DeploymentGroupInfo`, so a client can index the member and dereference the
//! structure instead of telling an absent member from an unconfigured one.
//!
//! The member names and the sentinel are FIXED text AWS reports for this class;
//! the numbers and ARNs around them are the group's own. The harness is the one
//! [`super::codedeploy_lifecycle`] drives the rest of this service with, so
//! every case goes through the same front door a client uses.
//!
//! The last test pins the declaration against the model: the published snapshot
//! declares neither member, so the shape is declared from this crate's overlay
//! model (`smithy-model/local-additions.json`, see
//! `smithy-model/LOCAL-ADDITIONS.md`), and everything that overlay restates must
//! still be what the snapshot says.

use serde_json::{json, Value};

use crate::codedeploy_lifecycle::{require_platform_members, Emulator};

/// The service role every deployment group here is created with.
const ROLE: &str = "arn:aws:iam::123456789012:role/CodeDeployRole";

/// The `bakeTime` of a group with none configured: no minutes at all.
const NO_BAKE_TIME: i64 = 0;

/// The `managedHookConfig$executionRoleArn` of a group with no managed-hook
/// execution role: the fixed sentinel, not an absent member and not an empty
/// string.
const NO_EXECUTION_ROLE: &str = "NONE";

/// One row of the create table: the case name, the compute platform of the
/// application, and the optional members the create request carries.
type CreateCase<'a> = (&'a str, &'a str, Value);

/// The published model snapshot this crate is generated from, embedded at compile
/// time so the local declaration is checked against the model rather than against
/// a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-codedeploy-codedeploy-20141006.json"
));

/// The overlay model `DeploymentGroupInfo` is declared from, embedded for the same
/// reason: what it restates of the snapshot must still match the snapshot.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the local declaration is of.
const GROUP_SHAPE: &str = "com.amazonaws.codedeploy#DeploymentGroupInfo";

/// The two members the overlay adds, which the snapshot declares nowhere.
const ADDED_MEMBERS: &[&str] = &["bakeTime", "managedHookConfig"];

/// The shape the overlay adds for the second of them.
const ADDED_SHAPE: &str = "com.amazonaws.codedeploy#ManagedHookConfig";

/// The shapes the overlay restates for their TYPE alone: codegen resolves a
/// STRUCTURE member through the Rust field's type (the modelled type in
/// `shared_types`), reading only the shape's type from the model, so restating
/// their members would be a second copy of a member list nothing reads.
const TYPE_ONLY_SHAPES: &[&str] = &[
    "com.amazonaws.codedeploy#EC2TagFilter",
    "com.amazonaws.codedeploy#TagFilter",
    "com.amazonaws.codedeploy#AutoScalingGroup",
    "com.amazonaws.codedeploy#TriggerConfig",
    "com.amazonaws.codedeploy#ECSService",
    "com.amazonaws.codedeploy#RevisionLocation",
    "com.amazonaws.codedeploy#AlarmConfiguration",
    "com.amazonaws.codedeploy#AutoRollbackConfiguration",
    "com.amazonaws.codedeploy#DeploymentStyle",
    "com.amazonaws.codedeploy#BlueGreenDeploymentConfiguration",
    "com.amazonaws.codedeploy#LoadBalancerInfo",
    "com.amazonaws.codedeploy#LastDeploymentInfo",
    "com.amazonaws.codedeploy#EC2TagSet",
    "com.amazonaws.codedeploy#OnPremisesTagSet",
    "com.amazonaws.codedeploy#EC2DeploymentOptions",
];

/// A model document's `shapes` object.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("a model document parses")
        .get("shapes")
        .cloned()
        .expect("a model document carries a shapes object")
}

/// `value` with every documentation trait removed, at any depth — prose is not
/// part of what codegen reads, and the overlay carries none of it — and with a
/// `traits` object left empty by that removal dropped, so a member the snapshot
/// only documents restates as the bare target it is.
fn without_docs(value: &Value) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(name, _)| name.as_str() != "smithy.api#documentation")
                .map(|(name, value)| (name.clone(), without_docs(value)))
                .filter(|(name, value)| {
                    name.as_str() != "traits"
                        || !value.as_object().is_some_and(serde_json::Map::is_empty)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_docs).collect()),
        scalar => scalar.clone(),
    }
}

/// RULE: the overlay the local declaration is generated from restates the
/// snapshot EXACTLY — every member against the snapshot's own target and traits,
/// every restated shape as the snapshot declares it — and adds only the two
/// members AWS reports and the snapshot lacks. A refreshed snapshot that declares
/// either member, renames a target or changes a constraint fails here instead of
/// silently making the wire narrower or wider than the model.
#[test]
fn the_overlay_restates_the_snapshot_but_for_the_two_members_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");
    let mut differences: Vec<String> = Vec::new();

    for (shape_id, declared) in restated {
        if shape_id == ADDED_SHAPE {
            if !snapshot[shape_id].is_null() {
                differences.push(format!(
                    "{shape_id}: the snapshot now declares it, so the local declaration \
                     should give way to the modelled shape"
                ));
            }
            continue;
        }
        let modelled = &snapshot[shape_id];
        if modelled.is_null() {
            differences.push(format!(
                "{shape_id}: restated by the overlay, but the snapshot declares no such shape"
            ));
            continue;
        }

        if shape_id == GROUP_SHAPE {
            let declared_members = declared["members"]
                .as_object()
                .expect("the overlay declares the group's members");
            let modelled_members = modelled["members"]
                .as_object()
                .expect("the snapshot declares the group's members");
            for (member, modelled_member) in modelled_members {
                let restated_member = without_docs(&declared_members[member]);
                if restated_member != without_docs(modelled_member) {
                    differences.push(format!(
                        "{shape_id}${member}: expected the snapshot's {:?}, overlay has {:?}",
                        without_docs(modelled_member),
                        restated_member
                    ));
                }
            }
            let added: Vec<&str> = declared_members
                .keys()
                .filter(|member| !modelled_members.contains_key(*member))
                .map(String::as_str)
                .collect();
            if added != ADDED_MEMBERS {
                differences.push(format!(
                    "{shape_id}: may add {ADDED_MEMBERS:?} and nothing else, adds {added:?}"
                ));
            }
            continue;
        }

        if TYPE_ONLY_SHAPES.contains(&shape_id.as_str()) {
            if declared["type"] != modelled["type"] {
                differences.push(format!(
                    "{shape_id}: expected the snapshot's type {:?}, overlay has {:?}",
                    modelled["type"], declared["type"]
                ));
            }
            if !declared["members"]
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
            {
                differences.push(format!(
                    "{shape_id}: restated for its type alone, so it must declare no members"
                ));
            }
            continue;
        }

        if without_docs(declared) != without_docs(modelled) {
            differences.push(format!(
                "{shape_id}: expected the snapshot's {:?}, overlay has {:?}",
                without_docs(modelled),
                without_docs(declared)
            ));
        }
    }

    assert!(
        differences.is_empty(),
        "the overlay must restate the snapshot: {}",
        differences.join("; ")
    );
}

/// Assert that `info` reports both service-supplied members as a group with
/// neither configured has them.
fn assert_members(case: &str, info: &Value) {
    assert_eq!(
        info["bakeTime"].as_i64(),
        Some(NO_BAKE_TIME),
        "case {case:?}: expected bakeTime {NO_BAKE_TIME} as a number, got {info:?}"
    );
    assert_eq!(
        info["managedHookConfig"],
        json!({"executionRoleArn": NO_EXECUTION_ROLE}),
        "case {case:?}: expected managedHookConfig to carry executionRoleArn \
         {NO_EXECUTION_ROLE:?}, got {info:?}"
    );
    assert_eq!(
        info["managedHookConfig"]["executionRoleArn"].as_str(),
        Some(NO_EXECUTION_ROLE),
        "case {case:?}: expected the sentinel as a string a client can \
         dereference, got {info:?}"
    );
}

/// The `deploymentGroupInfo` `GetDeploymentGroup` answers for `group`.
async fn read_group(emulator: &Emulator, application: &str, group: &str) -> Value {
    emulator
        .ok(
            "GetDeploymentGroup",
            json!({"applicationName": application, "deploymentGroupName": group}),
        )
        .await["deploymentGroupInfo"]
        .clone()
}

/// Create `application` on `platform` and one deployment group on it carrying
/// `extra`, answering the group's name.
async fn seed(emulator: &Emulator, application: &str, platform: &str, extra: &Value) -> String {
    emulator
        .ok(
            "CreateApplication",
            json!({"applicationName": application, "computePlatform": platform}),
        )
        .await;
    let group = format!("{application}-dg");
    let mut request = json!({
        "applicationName": application,
        "deploymentGroupName": group,
        "serviceRoleArn": ROLE,
    });
    for (member, value) in extra.as_object().into_iter().flatten() {
        request[member] = value.clone();
    }
    require_platform_members(platform, &mut request);
    emulator.ok("CreateDeploymentGroup", request).await;
    group
}

/// RULE: every group reports both members, and reports them as the values a
/// group with neither configured has.
///
/// Rows differ along what the rule generalises over: the compute platform of the
/// application the group belongs to (every value of `ComputePlatform`) and how
/// much optional configuration the creating request carried — none, each kind of
/// instance selector, a named deployment configuration, and a request that
/// carries several at once.
#[tokio::test]
async fn every_group_reports_the_members_the_service_supplies() {
    let emulator = Emulator::new();
    let cases: &[CreateCase<'_>] = &[
        ("a Server group with nothing optional", "Server", json!({})),
        (
            "a Server group selecting on-premises instances",
            "Server",
            json!({"onPremisesInstanceTagFilters": [
                {"Key": "Stage", "Value": "prod", "Type": "KEY_AND_VALUE"}
            ]}),
        ),
        (
            "a Server group selecting Amazon EC2 instances",
            "Server",
            json!({"ec2TagFilters": [{"Key": "Name", "Value": "web", "Type": "KEY_AND_VALUE"}]}),
        ),
        (
            "a Server group naming its deployment configuration",
            "Server",
            json!({"deploymentConfigName": "CodeDeployDefault.HalfAtATime"}),
        ),
        (
            "a Server group carrying several optional members",
            "Server",
            json!({
                "ec2TagFilters": [{"Key": "Name", "Value": "web", "Type": "KEY_AND_VALUE"}],
                "autoRollbackConfiguration": {"enabled": true, "events": ["DEPLOYMENT_FAILURE"]},
                "deploymentStyle": {
                    "deploymentType": "IN_PLACE",
                    "deploymentOption": "WITHOUT_TRAFFIC_CONTROL",
                },
                "terminationHookEnabled": true,
            }),
        ),
        ("a Lambda group", "Lambda", json!({})),
        ("an ECS group", "ECS", json!({})),
    ];

    for (index, (case, platform, extra)) in cases.iter().enumerate() {
        let application = format!("bake-app-{index:02}");
        let group = seed(&emulator, &application, platform, extra).await;

        let info = read_group(&emulator, &application, &group).await;
        assert_members(case, &info);

        // Reading the group again reports the same record: nothing about these
        // two members is minted per read.
        let again = read_group(&emulator, &application, &group).await;
        assert_eq!(
            again, info,
            "case {case:?}: a second read reports the same record, got {again:?}"
        );

        // The batch reader answers the SAME description of the group, so a
        // group does not describe itself differently per operation.
        let batched = emulator
            .ok(
                "BatchGetDeploymentGroups",
                json!({
                    "applicationName": application,
                    "deploymentGroupNames": [group],
                }),
            )
            .await["deploymentGroupsInfo"][0]
            .clone();
        assert_members(&format!("{case} read as a batch"), &batched);
        assert_eq!(
            batched, info,
            "case {case:?}: the batch must describe the group as the single read \
             does, got {batched:?}"
        );
    }
}

/// RULE: an update changes only what it names, so both service-supplied members
/// come back unchanged after any update.
///
/// Rows are successive updates on ONE group, differing along what the update
/// changes: an on-premises selector, an Amazon EC2 selector, the rollback
/// configuration, the termination hook, the service role, the deployment
/// configuration, and a selector cleared.
#[tokio::test]
async fn an_update_leaves_the_members_the_service_supplies_alone() {
    let emulator = Emulator::new();
    let application = "bake-updated";
    let group = seed(
        &emulator,
        application,
        "Server",
        &json!({"onPremisesInstanceTagFilters": [
            {"Key": "Stage", "Value": "first", "Type": "KEY_AND_VALUE"}
        ]}),
    )
    .await;
    let created = read_group(&emulator, application, &group).await;
    assert_members("created", &created);

    let cases: &[(&str, Value)] = &[
        (
            "the on-premises filters replaced",
            json!({"onPremisesInstanceTagFilters": [
                {"Key": "Stage", "Value": "second", "Type": "KEY_AND_VALUE"}
            ]}),
        ),
        (
            "an Amazon EC2 selector added",
            json!({"ec2TagFilters": [{"Key": "Name", "Value": "web", "Type": "KEY_AND_VALUE"}]}),
        ),
        (
            "the rollback configuration changed",
            json!({"autoRollbackConfiguration": {
                "enabled": true,
                "events": ["DEPLOYMENT_STOP_ON_REQUEST"],
            }}),
        ),
        ("the termination hook enabled", json!({"terminationHookEnabled": true})),
        (
            "the service role changed",
            json!({"serviceRoleArn": "arn:aws:iam::123456789012:role/OtherCodeDeployRole"}),
        ),
        (
            "the deployment configuration changed",
            json!({"deploymentConfigName": "CodeDeployDefault.AllAtOnce"}),
        ),
        (
            "the on-premises filters cleared",
            json!({"onPremisesInstanceTagFilters": []}),
        ),
    ];

    for (case, patch) in cases {
        let mut request = json!({
            "applicationName": application,
            "currentDeploymentGroupName": group,
        });
        for (member, value) in patch.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        emulator.ok("UpdateDeploymentGroup", request).await;

        let info = read_group(&emulator, application, &group).await;
        assert_members(case, &info);
        assert_eq!(
            info["deploymentGroupId"], created["deploymentGroupId"],
            "case {case:?}: an update leaves the group's identity alone, got {info:?}"
        );
    }
}
