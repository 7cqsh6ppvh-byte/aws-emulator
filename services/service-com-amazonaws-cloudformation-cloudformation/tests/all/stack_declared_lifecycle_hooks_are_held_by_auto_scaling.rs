// SPDX-License-Identifier: CC0-1.0

//! A lifecycle hook a stack DECLARES, read back through the wire of the service that owns it.
//!
//! RULE under test: **an `AWS::AutoScaling::LifecycleHook` a template declares is materialised
//! in Amazon EC2 Auto Scaling itself, on the group its `AutoScalingGroupName` resolves to and
//! under the name the stack publishes as that resource's `Ref`, carrying the members the
//! declaration states and the documented value of every member it leaves out — so that
//! service's own `DescribeLifecycleHooks` answers with it, whether the read names the hook or
//! names none; and a revision that DROPS the declaration removes the hook from that service,
//! so a read narrowed to its name then answers with nothing while the group it was on stays.**
//!
//! Why it matters: declaring hooks in the template is how a client (and CDK's L2 Auto Scaling
//! group) provisions them. A stack that reports `CREATE_COMPLETE` while the group holds no hook
//! tells the client the drain, warm-up or bootstrap action it declared is in place when nothing
//! will ever run it — and makes the matching removal unobservable, so a hook that was removed
//! cannot be told from one that was never created.
//!
//! The rows differ along what the rule generalises over: whether the declaration NAMES the hook
//! or leaves the name to CloudFormation, WHICH transition it acts on, the heartbeat timeout
//! (stated at each published bound and left out), the default result (each value of the
//! member's published set and left out), and whether it carries notification metadata. The
//! reads differ along the filter they carry: none, the hook's own name, two names at once, and
//! a name no hook of the group has.
//!
//! Nothing here waits out a span: the group launches no instance and no hook is ever triggered,
//! so what each case observes is the stack's own settled status and the owning service's answer,
//! never how fast the host runs.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::harness::{
    call, create_stack, member, router, settled_stack, stack_event_reasons, xml_blocks, xml_text,
    REGION,
};
use crate::stack_lifecycle::autoscaling;

/// The stack this suite deploys, and the group every declared hook hangs off.
const STACK: &str = "asg-declared-hooks";
const GROUP_LOGICAL_ID: &str = "Asg";

/// The AMI the launch template names, in Amazon EC2's own id form.
const IMAGE_ID: &str = "ami-00000000000000001";

/// The Availability Zone the group places instances in, one of [`REGION`]'s.
const ZONE: &str = "us-east-1a";

/// The transitions a hook can act on, from `LifecycleHook$LifecycleTransition`'s own published
/// set: "Valid values: `autoscaling:EC2_INSTANCE_LAUNCHING` |
/// `autoscaling:EC2_INSTANCE_TERMINATING`".
const LAUNCHING: &str = "autoscaling:EC2_INSTANCE_LAUNCHING";
const TERMINATING: &str = "autoscaling:EC2_INSTANCE_TERMINATING";

/// The actions a hook can take when its timeout elapses, from `LifecycleHook$DefaultResult`'s
/// own published set: "Valid values: `CONTINUE` | `ABANDON`".
const CONTINUE: &str = "CONTINUE";
const ABANDON: &str = "ABANDON";

/// The bounds Amazon EC2 Auto Scaling accepts a `HeartbeatTimeout` between, and what a hook
/// written WITHOUT one carries: "The default value is 3600 seconds (1 hour)"
/// (`PutLifecycleHookType$HeartbeatTimeout`).
const MIN_HEARTBEAT: i64 = 30;
const MAX_HEARTBEAT: i64 = 7200;
const DEFAULT_HEARTBEAT: i64 = 3600;

/// What a hook written without a `DefaultResult` carries: "The default value is `ABANDON`"
/// (`PutLifecycleHookType$DefaultResult`).
const DEFAULT_RESULT: &str = ABANDON;

/// The ceiling on how long an instance may stay in a wait state, from
/// `LifecycleHook$GlobalTimeout`: "The maximum is 172800 seconds (48 hours) or 100 times
/// `HeartbeatTimeout`, whichever is smaller" — which makes the reported global timeout a value
/// DERIVED from the heartbeat the declaration states, so a row asserts it rather than a
/// constant.
const MAX_GLOBAL_TIMEOUT: i64 = 172_800;

fn global_timeout(heartbeat: i64) -> i64 {
    (heartbeat * 100).min(MAX_GLOBAL_TIMEOUT)
}

/// A name no hook of the group has, inside the modelled `^[A-Za-z0-9\-_\/]+$` pattern of a
/// `LifecycleHookNames` member, for the read that narrows to nothing the group holds.
const UNHELD_NAME: &str = "hook-the-stack-never-declared";

/// One declared hook: how the template states it, and what the owning service must then report.
struct Row {
    /// What the case is called when an assertion names it.
    case: &'static str,
    /// The logical id the template declares it under, which is also the output that publishes
    /// its `Ref`.
    logical_id: &'static str,
    /// The `LifecycleHookName` the declaration states, or `None` to leave the name to
    /// CloudFormation.
    declared_name: Option<&'static str>,
    transition: &'static str,
    /// The `HeartbeatTimeout` and `DefaultResult` the declaration states, each `None` where it
    /// states none — in which case the hook must carry that member's documented default.
    heartbeat: Option<i64>,
    default_result: Option<&'static str>,
    metadata: Option<&'static str>,
    /// Whether the revision that updates the stack still declares it.
    kept: bool,
}

/// Every hook the created stack declares, spanning the forms a declaration takes.
const ROWS: &[Row] = &[
    Row {
        case: "every member stated, on the launching transition",
        logical_id: "HookEveryMember",
        declared_name: Some("declared-at-launch"),
        transition: LAUNCHING,
        heartbeat: Some(60),
        default_result: Some(ABANDON),
        metadata: Some("drain the node before it serves"),
        kept: true,
    },
    Row {
        case: "the heartbeat at its published maximum, continuing on timeout",
        logical_id: "HookMaxHeartbeat",
        declared_name: Some("declared_at/terminate"),
        transition: TERMINATING,
        heartbeat: Some(MAX_HEARTBEAT),
        default_result: Some(CONTINUE),
        metadata: None,
        kept: true,
    },
    Row {
        case: "the heartbeat at its published minimum, named by CloudFormation",
        logical_id: "HookMinHeartbeat",
        declared_name: None,
        transition: TERMINATING,
        heartbeat: Some(MIN_HEARTBEAT),
        default_result: Some(CONTINUE),
        metadata: Some("the shortest wait the service takes"),
        kept: false,
    },
    Row {
        case: "only the member a hook cannot be written without",
        logical_id: "HookBareMinimum",
        declared_name: None,
        transition: LAUNCHING,
        heartbeat: None,
        default_result: None,
        metadata: None,
        kept: false,
    },
];

/// The hook `row` must be reported as, under the name the stack published for it.
fn expected(row: &Row, group: &str, name: &str) -> ReportedHook {
    let heartbeat = row.heartbeat.unwrap_or(DEFAULT_HEARTBEAT);
    ReportedHook {
        name: name.to_string(),
        group: group.to_string(),
        transition: row.transition.to_string(),
        heartbeat: heartbeat.to_string(),
        global_timeout: global_timeout(heartbeat).to_string(),
        default_result: row.default_result.unwrap_or(DEFAULT_RESULT).to_string(),
        metadata: row.metadata.unwrap_or_default().to_string(),
    }
}

/// One hook as `DescribeLifecycleHooks` reports it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReportedHook {
    name: String,
    group: String,
    transition: String,
    heartbeat: String,
    global_timeout: String,
    default_result: String,
    metadata: String,
}

/// The template the stack is created from or updated to: the launch template and the group every
/// hook hangs off, the hooks `declared` states, and the outputs that publish every resource's
/// `Ref` — the handle a client reads each hook back by.
fn template(declared: &[&Row]) -> String {
    let mut resources = json!({
        "Lt": {
            "Type": "AWS::EC2::LaunchTemplate",
            "Properties": {
                "LaunchTemplateData": {"ImageId": IMAGE_ID, "InstanceType": "t3.micro"},
            },
        },
        GROUP_LOGICAL_ID: {
            "Type": "AWS::AutoScaling::AutoScalingGroup",
            "Properties": {
                "MinSize": "0",
                "MaxSize": "1",
                "DesiredCapacity": "0",
                "AvailabilityZones": [ZONE],
                "LaunchTemplate": {
                    "LaunchTemplateId": {"Ref": "Lt"},
                    "Version": {"Fn::GetAtt": ["Lt", "LatestVersionNumber"]},
                },
            },
        },
    });
    let mut outputs = json!({GROUP_LOGICAL_ID: {"Value": {"Ref": GROUP_LOGICAL_ID}}});
    for row in declared {
        let mut properties = json!({
            "AutoScalingGroupName": {"Ref": GROUP_LOGICAL_ID},
            "LifecycleTransition": row.transition,
        });
        if let Some(name) = row.declared_name {
            properties["LifecycleHookName"] = json!(name);
        }
        if let Some(heartbeat) = row.heartbeat {
            properties["HeartbeatTimeout"] = json!(heartbeat);
        }
        if let Some(result) = row.default_result {
            properties["DefaultResult"] = json!(result);
        }
        if let Some(metadata) = row.metadata {
            properties["NotificationMetadata"] = json!(metadata);
        }
        resources[row.logical_id] = json!({
            "Type": "AWS::AutoScaling::LifecycleHook",
            "Properties": properties,
        });
        outputs[row.logical_id] = json!({"Value": {"Ref": row.logical_id}});
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// One output of the settled stack, by key — a stack that published no value for a resource is
/// of no use to a client, so the value is asserted present.
fn output(case: &str, described: &str, key: &str) -> String {
    let outputs = xml_blocks(described, "Outputs")
        .into_iter()
        .next()
        .unwrap_or_default();
    xml_blocks(&outputs, "member")
        .into_iter()
        .find_map(|entry| {
            (xml_text(&entry, "OutputKey").as_deref() == Some(key))
                .then(|| xml_text(&entry, "OutputValue"))
                .flatten()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no output named {key:?} in {described}"))
}

/// The hooks Amazon EC2 Auto Scaling reports for `group` right now, narrowed to `filter` (every
/// hook of the group where it is empty), sorted so a case binds WHICH hooks rather than an order
/// the model does not document.
async fn reported_hooks(
    case: &str,
    router: &MultiServiceRouter,
    group: &str,
    filter: &[&str],
) -> Vec<ReportedHook> {
    let mut params: Vec<(String, String)> =
        vec![("AutoScalingGroupName".to_string(), group.to_string())];
    for (index, name) in filter.iter().enumerate() {
        params.push((
            format!("LifecycleHookNames.member.{}", index + 1),
            (*name).to_string(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (status, body) = autoscaling(router, "DescribeLifecycleHooks", &borrowed).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLifecycleHooks({group}, {filter:?}) must answer 200, got \
         {status} {body}"
    );
    let mut reported: Vec<ReportedHook> = xml_blocks(&body, "member")
        .iter()
        .map(|entry| {
            let text = |tag: &str| xml_text(entry, tag).unwrap_or_default();
            ReportedHook {
                name: text("LifecycleHookName"),
                group: text("AutoScalingGroupName"),
                transition: text("LifecycleTransition"),
                heartbeat: text("HeartbeatTimeout"),
                global_timeout: text("GlobalTimeout"),
                default_result: text("DefaultResult"),
                metadata: text("NotificationMetadata"),
            }
        })
        .collect();
    reported.sort();
    reported
}

/// Whether Amazon EC2 Auto Scaling still holds `group`, so a case can tell a hook removed from a
/// group that stays from one that went with its group.
async fn holds_group(case: &str, router: &MultiServiceRouter, group: &str) -> bool {
    let (status, body) = autoscaling(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups({group}) must answer 200, got {status} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .any(|entry| xml_text(entry, "AutoScalingGroupName").as_deref() == Some(group))
}

/// Drive the stack through one operation and answer the body of the settled read.
async fn settle(case: &str, router: &MultiServiceRouter, expect: &str) -> String {
    let described = settled_stack(case, router, REGION, STACK).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some(expect),
        "case {case:?}: expected {expect}, got {described} with reasons {:?}",
        stack_event_reasons(router, REGION, STACK).await
    );
    described
}

#[tokio::test]
async fn a_stack_declared_lifecycle_hook_is_the_one_auto_scaling_reports_for_the_group() {
    let router = router();

    let declared: Vec<&Row> = ROWS.iter().collect();
    let (status, body) = create_stack(&router, STACK, &template(&declared), &[]).await;
    assert_eq!(
        status, 200,
        "CreateStack must answer 200, got {status} {body}"
    );
    let described = settle("the create", &router, status::CREATE_COMPLETE).await;
    let group = output("the create", &described, GROUP_LOGICAL_ID);

    // The name each hook was created under is the one the stack publishes for it: the declared
    // name where the declaration states one, and a name CloudFormation decided — not the logical
    // id — where it does not.
    let published: Vec<(&Row, String)> = ROWS
        .iter()
        .map(|row| {
            let name = output(row.case, &described, row.logical_id);
            match row.declared_name {
                Some(declared) => assert_eq!(
                    name, declared,
                    "case {:?}: expected the declared hook name, got {name:?}",
                    row.case
                ),
                None => assert!(
                    !name.is_empty() && name != row.logical_id,
                    "case {:?}: expected a name CloudFormation generated, got {name:?}",
                    row.case
                ),
            }
            (row, name)
        })
        .collect();

    // The UNNARROWED read: the group holds exactly the hooks the template declared.
    let mut wanted: Vec<ReportedHook> = published
        .iter()
        .map(|(row, name)| expected(row, &group, name))
        .collect();
    wanted.sort();
    assert_eq!(
        reported_hooks("every declared hook", &router, &group, &[]).await,
        wanted,
        "case \"every declared hook\": expected the group to hold every declared hook"
    );

    // ...and a read NARROWED to one hook's name answers with that hook alone, carrying what its
    // declaration stated and the documented default of every member it left out.
    for (row, name) in &published {
        assert_eq!(
            reported_hooks(row.case, &router, &group, &[name.as_str()]).await,
            vec![expected(row, &group, name)],
            "case {:?}: expected the narrowed read to answer with this hook alone",
            row.case
        );
    }

    // A read narrowed to TWO names answers with both, and one narrowed to a name no hook of the
    // group has answers with nothing rather than refusing the read or inventing a hook.
    let (first_row, first_name) = &published[0];
    let (second_row, second_name) = &published[1];
    let mut pair = vec![
        expected(first_row, &group, first_name),
        expected(second_row, &group, second_name),
    ];
    pair.sort();
    assert_eq!(
        reported_hooks(
            "two names at once",
            &router,
            &group,
            &[first_name.as_str(), second_name.as_str()]
        )
        .await,
        pair,
        "case \"two names at once\": expected both named hooks"
    );
    assert_eq!(
        reported_hooks("a name no hook has", &router, &group, &[UNHELD_NAME]).await,
        Vec::new(),
        "case \"a name no hook has\": expected no hook at all"
    );

    // The REVISION that drops some of the declarations: each dropped hook is gone from the
    // service — a read narrowed to its name answers with nothing — while the group it was on and
    // the hooks the revision keeps stay exactly as they were.
    let kept: Vec<&Row> = ROWS.iter().filter(|row| row.kept).collect();
    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", STACK),
            member("TemplateBody", &template(&kept)),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "UpdateStack must answer 200, got {status} {body}"
    );
    let described = settle("the update", &router, status::UPDATE_COMPLETE).await;
    assert_eq!(
        output("the update", &described, GROUP_LOGICAL_ID),
        group,
        "case \"the update\": expected the group to keep the identity the stack published"
    );

    for (row, name) in &published {
        let case = format!(
            "{} {}",
            if row.kept { "kept:" } else { "dropped:" },
            row.case
        );
        let narrowed = reported_hooks(&case, &router, &group, &[name.as_str()]).await;
        let wanted = if row.kept {
            vec![expected(row, &group, name)]
        } else {
            Vec::new()
        };
        assert_eq!(
            narrowed, wanted,
            "case {case:?}: expected {wanted:?} for the hook {name:?}, got {narrowed:?}"
        );
    }
    let mut wanted: Vec<ReportedHook> = published
        .iter()
        .filter(|(row, _)| row.kept)
        .map(|(row, name)| expected(row, &group, name))
        .collect();
    wanted.sort();
    assert_eq!(
        reported_hooks("after the revision", &router, &group, &[]).await,
        wanted,
        "case \"after the revision\": expected only the hooks the revision still declares"
    );
    assert!(
        holds_group("after the revision", &router, &group).await,
        "case \"after the revision\": expected the group the dropped hooks were on to stay"
    );
}
