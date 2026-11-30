// SPDX-License-Identifier: CC0-1.0

//! What a REJECTED replacement leaves behind: the physical resource the stack keeps.
//!
//! RULE: **CloudFormation takes down the physical resource a replacement supersedes only once
//! that replacement is IN FORCE — the update's cleanup phase, "the stack update was
//! successful, but CloudFormation is cleaning up the old resources" — so an update that fails
//! while its replacement is still being judged keeps the resource it would have replaced, and
//! the rollback that follows discards only the replacement: the retained physical resource is
//! never deleted, re-created or re-provisioned, and everything the owning service holds about
//! it — for an Auto Scaling group, the instances it is serving — is exactly what it held
//! before the update.** A rollback is a no-op on a retained resource.
//!
//! Why a client cares: `AutoScalingReplacingUpdate` with `WillReplace` exists precisely so a
//! bad revision is caught before it takes over. A client that reads
//! `UPDATE_ROLLBACK_COMPLETE` as "nothing happened to my fleet" and finds a fresh set of
//! instance ids has lost every id it recorded for log correlation, for target-group
//! registration and for in-guest state — which makes the policy more dangerous than no update
//! policy at all.
//!
//! The rows span what the rule generalises over: how many instances the retained group is
//! serving (one and two, so the set the rule is about is not a single id), which part of the
//! group's launch configuration the update moves — the launch template RESOURCE behind it
//! alone, and the group's own `LaunchTemplate` specification with it — and, as the other side
//! of the same rule, a replacement whose instances report a SUCCESS, which IS in force: there
//! the superseded group is taken down and the instances the stack serves are the
//! replacement's.

use std::time::{Duration, Instant};

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    autoscaling, call, create_stack, describe_stack, member, router, xml_text, xml_texts,
};

/// The AMI the rows' instances launch from, in Amazon EC2's own id form.
const IMAGE_ID: &str = "ami-00000000000000001";

/// A published instance type, which is what Amazon EC2 launches from.
const INSTANCE_TYPE: &str = "t3.micro";

/// The logical id the group — and so the gate its instances signal — is declared under.
const GROUP: &str = "Group";

/// How long a row gives one stack operation to reach a terminal status: generous room for the
/// spans this emulator's own clock owes (the instances coming up, the replacement's create, the
/// rollback behind a rejected replacement) on a loaded machine, and far short of the `PT15M`
/// every row's `CreationPolicy` asks its wait to run for — so a row that fails here failed
/// because nothing terminal was ever reported rather than because the host was slow.
const SETTLING_DEADLINE: Duration = Duration::from_secs(120);

/// How often a row re-reads the stack or the owning service, exactly as a client's waiter
/// polls.
const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// One row: the fleet the stack starts from, the change its update makes, what the
/// replacement's instances report, and whether that replacement ends up in force.
#[derive(Debug)]
struct Row {
    case: &'static str,
    stack: &'static str,
    /// `DesiredCapacity`, which is also the gate's `Count`.
    instances: usize,
    /// The version the group's own `LaunchTemplate` specification names at CREATE time, and
    /// the one the update names: a row that moves it changes the group's own launch
    /// configuration property beside the launch template resource behind it.
    created_version: &'static str,
    updated_version: &'static str,
    /// The exit code the replacement's bootstrap reports: non-zero is the FAILURE signal that
    /// rejects it.
    exit_code: &'static str,
    /// The `StackStatus` the update settles in.
    settles: &'static str,
    /// Whether the replacement ends up IN FORCE: a success quorum commits it, and the group
    /// it superseded is taken down.
    replacement_in_force: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a rejected replacement of a group serving two instances, forced by the \
                   launch template resource behind it",
            stack: "retained-replacement-rejected-two",
            instances: 2,
            created_version: LATEST_VERSION,
            updated_version: LATEST_VERSION,
            exit_code: "1",
            settles: "UPDATE_ROLLBACK_COMPLETE",
            replacement_in_force: false,
        },
        Row {
            case: "a rejected replacement of a group serving one instance, forced by the \
                   group's own launch template specification moving to another version",
            stack: "retained-replacement-rejected-one",
            instances: 1,
            created_version: DEFAULT_VERSION,
            updated_version: LATEST_VERSION,
            exit_code: "1",
            settles: "UPDATE_ROLLBACK_COMPLETE",
            replacement_in_force: false,
        },
        Row {
            case: "a replacement whose instances report a SUCCESS is in force, and the group \
                   it superseded is taken down",
            stack: "retained-replacement-committed",
            instances: 2,
            created_version: LATEST_VERSION,
            updated_version: LATEST_VERSION,
            exit_code: "0",
            settles: "UPDATE_COMPLETE",
            replacement_in_force: true,
        },
    ]
}

/// The two version words `LaunchTemplateSpecification$Version` documents beside a number —
/// "the version number, `$Latest`, or `$Default`" — each of which names a version of the
/// template rather than one of this suite's choosing. `$Latest` is the revision the update
/// writes, and `$Default` the one the template was created with.
const LATEST_VERSION: &str = "$Latest";
const DEFAULT_VERSION: &str = "$Default";

/// The boot configuration of an instance that reports the outcome of its own bootstrap through
/// the helper script `CreationPolicy` documents: a non-zero exit code is the failure of that
/// bootstrap. `generation` is what makes one revision's configuration differ from another's.
fn signals_the_bootstrap(exit_code: &str, generation: &str) -> String {
    format!(
        "#!/bin/bash\n# generation {generation}\n/opt/aws/bin/cfn-signal -e {exit_code} --stack \
         my-stack --resource {GROUP} --region us-east-1\n"
    )
}

/// A template whose Auto Scaling group carries the `CreationPolicy` its instances signal and
/// the `UpdatePolicy` that asks for the GROUP itself to be replaced by an update.
fn group_template(instances: usize, user_data: &str, version: &str) -> String {
    json!({"Resources": {
        "Launch": {
            "Type": "AWS::EC2::LaunchTemplate",
            "Properties": {"LaunchTemplateData": {
                "ImageId": IMAGE_ID,
                "InstanceType": INSTANCE_TYPE,
                "UserData": {"Fn::Base64": user_data},
            }},
        },
        GROUP: {
            "Type": "AWS::AutoScaling::AutoScalingGroup",
            "Properties": {
                "MinSize": "1",
                "MaxSize": "4",
                "DesiredCapacity": instances.to_string(),
                "AvailabilityZones": ["us-east-1a"],
                "LaunchTemplate": {
                    "LaunchTemplateId": {"Ref": "Launch"},
                    "Version": version,
                },
            },
            "CreationPolicy": {"ResourceSignal": {"Count": instances, "Timeout": "PT15M"}},
            "UpdatePolicy": {"AutoScalingReplacingUpdate": {"WillReplace": true}},
        },
    }})
    .to_string()
}

/// The `StackStatus` a stack reports right now.
async fn stack_status(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = describe_stack(router, stack).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStacks({stack}) to answer, got {code} {body}"
    );
    xml_text(&body, "StackStatus").unwrap_or_default()
}

/// The status one stack operation settles in, polled until it is terminal exactly as a
/// client's waiter polls.
async fn settled_status(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let deadline = Instant::now() + SETTLING_DEADLINE;
    loop {
        let status = stack_status(case, router, stack).await;
        if !status.ends_with("_IN_PROGRESS") {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the operation to reach a terminal status within \
             {SETTLING_DEADLINE:?}, got {status:?}; events {:?}",
            event_trail(router, stack).await
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every `logical:status:reason` triple the stack's event stream carries, newest first: what a
/// failing row reports, so a failure names which resource the stack acted on and why.
async fn event_trail(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (_, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    crate::stack_lifecycle::xml_blocks(&body, "member")
        .iter()
        .map(|event| {
            format!(
                "{}:{}:{}",
                xml_text(event, "LogicalResourceId").unwrap_or_default(),
                xml_text(event, "ResourceStatus").unwrap_or_default(),
                xml_text(event, "ResourceStatusReason").unwrap_or_default()
            )
        })
        .collect()
}

/// The physical id the stack reports for one of its resources, or the empty string where it
/// reports none.
async fn physical_id(router: &MultiServiceRouter, stack: &str, logical_id: &str) -> String {
    let (_, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// The ids of the instances Amazon EC2 Auto Scaling reports IN SERVICE in one group, sorted —
/// the one reader of that set in this suite, so the fleet read before an update and the one
/// read after it cannot be read differently. A group the service no longer holds reports none.
async fn in_service_instance_ids(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
) -> Vec<String> {
    let (code, body) = autoscaling(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon EC2 Auto Scaling to describe {group}, got {code} {body}"
    );
    let mut in_service: Vec<String> = xml_texts(&body, "InstanceId")
        .into_iter()
        .zip(xml_texts(&body, "LifecycleState"))
        .filter(|(_, state)| state == "InService")
        .map(|(instance_id, _)| instance_id)
        .collect();
    in_service.sort();
    in_service
}

/// The ids of the instances one group is serving once it serves `expected` of them, polled
/// for: a group the owning service has just been asked for brings its instances up on its own
/// clock, so what a row waits for is that set rather than a span.
async fn settled_instance_ids(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
    expected: usize,
) -> Vec<String> {
    let deadline = Instant::now() + SETTLING_DEADLINE;
    loop {
        let in_service = in_service_instance_ids(case, router, group).await;
        if in_service.len() >= expected {
            return in_service;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the owning service to report {expected} instance(s) in \
             service in {group} within {SETTLING_DEADLINE:?}, got {in_service:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Each Auto Scaling group the owning service holds, sorted.
async fn groups_the_service_holds(case: &str, router: &MultiServiceRouter) -> Vec<String> {
    let (code, body) = autoscaling(router, "DescribeAutoScalingGroups", &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected Amazon EC2 Auto Scaling to describe its groups, got {code} \
         {body}"
    );
    let mut names = xml_texts(&body, "AutoScalingGroupName");
    names.sort();
    names.dedup();
    names
}

/// The groups the owning service holds once it holds exactly `expected`, polled for: the group
/// a deployment asked for and the one it discarded are that service's own to create and remove
/// on its own clock, so what a row waits for is the SET it ends up holding rather than a span.
async fn settled_groups_the_service_holds(
    case: &str,
    router: &MultiServiceRouter,
    expected: &[String],
) -> Vec<String> {
    let deadline = Instant::now() + SETTLING_DEADLINE;
    loop {
        let held = groups_the_service_holds(case, router).await;
        if held == expected {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected Amazon EC2 Auto Scaling to hold exactly {expected:?} \
             within {SETTLING_DEADLINE:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn a_rejected_replacement_leaves_the_retained_group_exactly_as_it_was() {
    for row in rows() {
        let case = row.case;
        let stack = row.stack;
        let router = router();
        // The configuration the stack is CREATED with: a bootstrap that succeeds, so the
        // create's own gate is released by its instances and the row starts from a group that
        // is really serving.
        let created = group_template(
            row.instances,
            &signals_the_bootstrap("0", "one"),
            row.created_version,
        );
        let (code, body) = create_stack(&router, stack, &created, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to succeed, got {code} {body}"
        );
        let status = settled_status(case, &router, stack).await;
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: expected the signalled create to complete, got {status:?}; events \
             {:?}",
            event_trail(&router, stack).await
        );
        let group_before = physical_id(&router, stack, GROUP).await;
        assert!(
            !group_before.is_empty(),
            "case {case:?}: expected the created stack to report a group"
        );
        let instances_before =
            settled_instance_ids(case, &router, &group_before, row.instances).await;
        assert_eq!(
            instances_before.len(),
            row.instances,
            "case {case:?}: expected the created group to serve {} instance(s), got \
             {instances_before:?}",
            row.instances
        );

        // The update: the launch template behind the group takes a new revision, and the
        // group's own specification names whichever version this row asks for — both of them
        // changes the `UpdatePolicy` governs — with the replacement's instances reporting the
        // row's own bootstrap outcome.
        let changed = group_template(
            row.instances,
            &signals_the_bootstrap(row.exit_code, "two"),
            row.updated_version,
        );
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[member("StackName", stack), member("TemplateBody", &changed)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected UpdateStack to be accepted, got {code} {body}"
        );
        let status = settled_status(case, &router, stack).await;
        assert_eq!(
            status, row.settles,
            "case {case:?}: expected the update to settle on {:?}, got {status:?}; events {:?}",
            row.settles,
            event_trail(&router, stack).await,
        );

        // The group the stack publishes: the one it already had where the replacement was
        // rejected, and a new one where the replacement is in force.
        let group_after = physical_id(&router, stack, GROUP).await;
        assert_eq!(
            group_after != group_before,
            row.replacement_in_force,
            "case {case:?}: expected the replacement to be in force: {}, got {group_after:?} \
             against {group_before:?}; events {:?}",
            row.replacement_in_force,
            event_trail(&router, stack).await
        );

        // ...and it is the ONE group the owning service holds either way: a rejected
        // replacement is discarded, and a committed one supersedes the group it replaced.
        let held =
            settled_groups_the_service_holds(case, &router, std::slice::from_ref(&group_after))
                .await;
        assert_eq!(
            held,
            vec![group_after.clone()],
            "case {case:?}: expected Amazon EC2 Auto Scaling to hold exactly the group the \
             stack reports, got {held:?}"
        );

        let instances_after =
            settled_instance_ids(case, &router, &group_after, row.instances).await;
        if !row.replacement_in_force {
            // THE RULE: the retained group was not touched at all — the instances it was
            // serving before the update are the ones it is serving after the rollback, the
            // same ids, not a fresh fleet of the same size.
            assert_eq!(
                instances_after, instances_before,
                "case {case:?}: expected the retained group {group_before} to keep serving the \
                 instances it had, got {instances_after:?} against {instances_before:?}; events \
                 {:?}",
                event_trail(&router, stack).await
            );
            continue;
        }
        // The other side of the same rule: a replacement that IS in force serves its own
        // instances, and nothing of the group it superseded is left serving.
        assert_eq!(
            instances_after.len(),
            row.instances,
            "case {case:?}: expected the replacement group {group_after} to serve {} \
             instance(s), got {instances_after:?}",
            row.instances
        );
        for instance in &instances_before {
            assert!(
                !instances_after.contains(instance),
                "case {case:?}: expected the superseded group's instance {instance} not to be \
                 serving the replacement, got {instances_after:?}"
            );
        }
        let still_serving = in_service_instance_ids(case, &router, &group_before).await;
        assert!(
            still_serving.is_empty(),
            "case {case:?}: expected the superseded group {group_before} to be gone, got \
             {still_serving:?} still in service"
        );
    }
}
