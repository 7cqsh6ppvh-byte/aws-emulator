// SPDX-License-Identifier: CC0-1.0

//! Which baseline a Patch Manager scan is performed AGAINST, and that the scan settles and is
//! counted whichever one that is.
//!
//! RULE under test: a send of `AWS-RunPatchBaseline` starts the patching operation on every
//! managed node the send resolved, performed against the baseline IN FORCE for that node —
//! the one its patch group is registered with for the node's own operating system, and the
//! default baseline of that operating system when the group has no registration for it — so
//! the node's invocation leaves `Pending` for the terminal `Success` within the span the clock
//! owes that move, naming the step that ran and the window it ran in, and the report the run
//! leaves is counted by `DescribePatchGroupState` under the group the node's patch-group tag
//! names. A group nothing was patched in holds no node.
//!
//! This suite is the BASELINE-IN-FORCE half of that rule, beside
//! [`crate::patch_group_state_of_launched_nodes`], which covers how a send ADDRESSES the node
//! and whose wire helpers (`ssm_ok`, `launch_tagged`, `invocation_when_finished`, `count`) and
//! document constants this suite reuses rather than keeping a second copy of. Every call goes
//! through the wire a client uses — an `awsJson1_1` `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` for Systems Manager, an `ec2Query` form POST for
//! Amazon EC2 and an `awsQuery` form POST for IAM — so the node under test is one this
//! emulator derived from a launch and nothing reaches into a state struct. Which baseline a
//! row's run was performed against is read back through `GetDefaultPatchBaseline` rather than
//! written here, so the assertion is against what this endpoint itself reports.
//!
//! The rows span what the rule generalises over: the node's operating system (Amazon Linux 2,
//! Amazon Linux 2023 and Windows Server), whether the baseline the group is registered with is
//! of the node's own operating system, whether the group has a registration at all, and
//! whether this endpoint holds the image the node was launched from (a well-formed AMI id it
//! holds none of is the row where the operating system falls back).
//!
//! Nothing here waits a fixed time: the registration and the invocation's move off `Pending`
//! are stored due instants, so a case LOOKS AGAIN until the condition holds or the deadline
//! passes, and nothing asserts on elapsed time.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_managed_node_registration::{
    create_profile, emulator, image_id, node_when_registered, Grant, Profile, AL2023_PARAMETER,
    EC2_PRINCIPAL,
};
use crate::parameter_store::REGION;
use crate::patch_group_state_of_launched_nodes::{
    baseline_for_group, count, invocation_when_finished, launch_tagged, ssm_ok, PATCH_DOCUMENT,
    PATCH_STEP, UNUSED_GROUP,
};

/// The public parameter an Amazon Linux 2 image id is resolved through.
const AL2_PARAMETER: &str = "/aws/service/ami-amazon-linux-latest/amzn2-ami-hvm-x86_64-gp2";

/// The same for a Windows Server image, so a row's node runs the Windows platform.
const WINDOWS_PARAMETER: &str =
    "/aws/service/ami-windows-latest/Windows_Server-2022-English-Full-Base";

/// A well-formed AMI id this endpoint holds no image of, which is the row whose node names no
/// distribution to read an operating system off.
const UNHELD_IMAGE: &str = "ami-00000000000000042";

/// The `OperatingSystem` values the rows name, from the modelled enum
/// (`smithy_query(query="shape",shape="OperatingSystem")`).
const AMAZON_LINUX_2: &str = "AMAZON_LINUX_2";
const AMAZON_LINUX_2023: &str = "AMAZON_LINUX_2023";
const WINDOWS: &str = "WINDOWS";

/// The status a scan this endpoint performed ends in.
const SUCCESS: &str = "Success";

/// The tag key whose value names a node's patch group, in the spelling that carries a space
/// ("the tag key must be `Patch Group` or `PatchGroup`", AWS Systems Manager User Guide, "Add
/// nodes to a patch group").
const PATCH_GROUP_TAG: &str = "Patch Group";

/// The baseline this endpoint reports as the DEFAULT of `operating_system`, which is the one in
/// force for a node whose group has no baseline registered for its operating system.
async fn default_baseline(
    router: &MultiServiceRouter,
    case: &str,
    operating_system: &str,
) -> String {
    let read = ssm_ok(
        router,
        case,
        "GetDefaultPatchBaseline",
        &json!({ "OperatingSystem": operating_system }),
    )
    .await;
    read["BaselineId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the default read reports a BaselineId, got {read}")
        })
        .to_string()
}

/// Send the patch-baseline document to `instance_id` for a `Scan`, as the command id the send
/// minted.
async fn scan(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let sent = ssm_ok(
        router,
        case,
        "SendCommand",
        &json!({
            "DocumentName": PATCH_DOCUMENT,
            "InstanceIds": [instance_id],
            "Parameters": { "Operation": ["Scan"] },
        }),
    )
    .await;
    sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a send reports a CommandId, got {sent}"))
        .to_string()
}

/// The high-level report this endpoint holds for `instance_id`, or `Value::Null` for a node no
/// patching operation has reported for.
async fn report(router: &MultiServiceRouter, case: &str, instance_id: &str) -> Value {
    let read = ssm_ok(
        router,
        case,
        "DescribeInstancePatchStates",
        &json!({ "InstanceIds": [instance_id] }),
    )
    .await;
    read["InstancePatchStates"]
        .as_array()
        .and_then(|states| states.first().cloned())
        .unwrap_or(Value::Null)
}

/// The baseline id `named` names, whichever spelling it is written in: the baseline a patching
/// operation reports is named by its id, while the default of an operating system Systems
/// Manager predefines is named by the ARN that id sits at the end of.
fn baseline_id_of(named: &str) -> &str {
    named.split('/').next_back().unwrap_or(named)
}

/// One row: the image the node runs, the operating system of the baseline its group is
/// registered with (if any), and the operating system the node is therefore patched against.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// The instance profile the row's node runs as, one per row.
    profile: &'static str,
    /// The public parameter the image is resolved through, or `None` for [`UNHELD_IMAGE`].
    parameter: Option<&'static str>,
    /// The operating system of the baseline registered for the row's group, or `None` for a
    /// group with no registration at all.
    registered_os: Option<&'static str>,
    /// The operating system the node is patched against, which decides whether that
    /// registration is the baseline in force. For the row whose image this endpoint holds
    /// none of, this is the Amazon Linux release the crate falls back to for a node whose
    /// image names no distribution (`state::patch_runs::FALLBACK_LINUX_OPERATING_SYSTEM`) —
    /// the emulator's own chosen policy, not something AWS publishes; the baseline itself is
    /// still read back through `GetDefaultPatchBaseline`.
    node_os: &'static str,
    /// The patch group the row's node is tagged into, one per row so the group reads do not
    /// mix.
    group: &'static str,
}

/// The rows, each with its own profile, group and node.
fn rows() -> Vec<Case> {
    vec![
        Case {
            case: "an Amazon Linux 2 node whose group's baseline is of its own system",
            profile: "patch-scan-al2",
            parameter: Some(AL2_PARAMETER),
            registered_os: Some(AMAZON_LINUX_2),
            node_os: AMAZON_LINUX_2,
            group: "patch-scan-al2-fleet",
        },
        Case {
            case: "an Amazon Linux 2023 node whose group's baseline is of another system",
            profile: "patch-scan-al2023",
            parameter: Some(AL2023_PARAMETER),
            registered_os: Some(AMAZON_LINUX_2),
            node_os: AMAZON_LINUX_2023,
            group: "patch-scan-mismatched-fleet",
        },
        Case {
            case: "a node whose group has no baseline registered at all",
            profile: "patch-scan-defaulted",
            parameter: Some(AL2_PARAMETER),
            registered_os: None,
            node_os: AMAZON_LINUX_2,
            group: "patch-scan-defaulted-fleet",
        },
        Case {
            case: "a node launched from an image this endpoint holds none of",
            profile: "patch-scan-unheld-image",
            parameter: None,
            registered_os: Some(AMAZON_LINUX_2),
            node_os: AMAZON_LINUX_2023,
            group: "patch-scan-unheld-image-fleet",
        },
        Case {
            case: "a Windows node whose group's baseline is of a Linux system",
            profile: "patch-scan-windows",
            parameter: Some(WINDOWS_PARAMETER),
            registered_os: Some(AMAZON_LINUX_2),
            node_os: WINDOWS,
            group: "patch-scan-windows-fleet",
        },
    ]
}

/// RULE: the scan a send of the published patch-baseline document starts runs against the
/// baseline in force for the node, settles the node's invocation at a terminal `Success`, and
/// leaves the report the patch-group read counts.
#[tokio::test]
async fn a_patch_scan_settles_and_is_counted_whatever_baseline_is_in_force() {
    let router = emulator();
    let table = rows();
    for row in &table {
        create_profile(
            &router,
            &Profile {
                name: row.profile,
                trusts: EC2_PRINCIPAL,
                // The AWS-managed policy a client attaches for this, which is how the
                // documented Patch Manager flow builds the profile.
                grant: Grant::AwsManaged,
            },
        )
        .await;
    }

    // Launch every row's node first, so the registration spans run side by side.
    let mut launched: Vec<String> = Vec::new();
    for row in &table {
        let image = match row.parameter {
            Some(parameter) => image_id(&router, parameter).await,
            None => UNHELD_IMAGE.to_string(),
        };
        launched.push(
            launch_tagged(
                &router,
                row.case,
                &image,
                row.profile,
                &[(PATCH_GROUP_TAG, row.group)],
            )
            .await,
        );
    }

    for (row, instance) in table.iter().zip(&launched) {
        let case = row.case;
        node_when_registered(&router, case, REGION, instance).await;
        let registered = match row.registered_os {
            Some(operating_system) => {
                Some(baseline_for_group(&router, case, operating_system, row.group).await)
            }
            None => None,
        };
        // The baseline in force for this node: the group's registration when it is of the
        // node's own operating system, and this endpoint's default for that system otherwise.
        let in_force = match registered.as_deref() {
            Some(baseline) if row.registered_os == Some(row.node_os) => baseline.to_string(),
            _ => default_baseline(&router, case, row.node_os).await,
        };

        let command_id = scan(&router, case, instance).await;
        let invocation = invocation_when_finished(&router, case, &command_id, instance).await;
        assert_eq!(
            invocation["Status"].as_str(),
            Some(SUCCESS),
            "case {case:?}: expected the scan on {instance} to end {SUCCESS}, got {invocation}"
        );
        assert_eq!(
            invocation["PluginName"].as_str(),
            Some(PATCH_STEP),
            "case {case:?}: the invocation names the step that ran, got {invocation}"
        );
        assert_eq!(
            invocation["ResponseCode"].as_i64(),
            Some(0),
            "case {case:?}: the step that performed the run succeeded, got {invocation}"
        );
        // "If the plugin hasn't started to run, the string is empty"
        // (`GetCommandInvocationResult$ExecutionStartDateTime`): a finished invocation reports
        // the window it ran in.
        for member in ["ExecutionStartDateTime", "ExecutionEndDateTime"] {
            assert!(
                invocation[member]
                    .as_str()
                    .is_some_and(|written| !written.is_empty()),
                "case {case:?}: a finished invocation reports {member}, got {invocation}"
            );
        }

        let reported = report(&router, case, instance).await;
        assert_eq!(
            reported["PatchGroup"].as_str(),
            Some(row.group),
            "case {case:?}: the report names the group the node's tag names, got {reported}"
        );
        assert_eq!(
            reported["BaselineId"].as_str().map(baseline_id_of),
            Some(baseline_id_of(&in_force)),
            "case {case:?}: the run is performed against the baseline in force for the node \
             ({in_force}), got {reported}"
        );
        assert_eq!(
            reported["Operation"].as_str(),
            Some("Scan"),
            "case {case:?}: the report names the operation the send asked for, got {reported}"
        );

        let group_state = ssm_ok(
            &router,
            case,
            "DescribePatchGroupState",
            &json!({ "PatchGroup": row.group }),
        )
        .await;
        assert_eq!(
            count(case, &group_state, "Instances"),
            1,
            "case {case:?}: the group holds the one node that was scanned in it, got \
             {group_state}"
        );
    }

    // A group no node is tagged into and nothing was patched in holds no node, which is what
    // makes the count above a count of the group's own nodes.
    let case = "a group nothing was patched in";
    let empty = ssm_ok(
        &router,
        case,
        "DescribePatchGroupState",
        &json!({ "PatchGroup": UNUSED_GROUP }),
    )
    .await;
    assert_eq!(
        count(case, &empty, "Instances"),
        0,
        "case {case:?}: expected {UNUSED_GROUP} to hold no node, got {empty}"
    );
}
