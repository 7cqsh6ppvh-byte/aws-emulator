// SPDX-License-Identifier: CC0-1.0

//! WHEN a patch-baseline run is finished, as the invocation of it reports.
//!
//! RULE under test: a command invocation reports the work this endpoint actually performed
//! for its node — so the patch-baseline step, which is performed by Systems Manager itself
//! against its own patch-compliance state while the send is served and reaches no node's
//! guest, is FINISHED when the send answers: the FIRST `GetCommandInvocation` after it
//! reports the terminal `Success`, the step that ran and its exit code, and the compliance
//! that run reported is already the compliance `DescribeInstancePatchStates` and
//! `DescribePatchGroupState` serve. Only an invocation whose work is still outstanding — a
//! script the node's agent has yet to run — stays non-terminal until the instant the clock
//! owes it, which the last test here pins.
//!
//! This is the ORDERING half of the patch-run rule, beside
//! [`crate::patch_scan_settles_whatever_baseline_is_in_force`] (which baseline a run is
//! performed against) and [`crate::patch_group_state_of_launched_nodes`] (how a send
//! addresses the node), whose wire helpers and document constants this suite reuses rather
//! than keeping a second copy of. Every call goes through the wire a client uses: an
//! `awsJson1_1` `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` for Systems Manager, an
//! `ec2Query` form POST for Amazon EC2 and an `awsQuery` form POST for IAM.
//!
//! The rows differ along what the rule generalises over: the patching OPERATION (`Scan` and
//! `Install`), how the send ADDRESSES the node (by id and by the tag that names its patch
//! group), the node's OPERATING SYSTEM (Amazon Linux 2, Amazon Linux 2023 and Windows
//! Server), and whether the node's patch group has a baseline registered for it at all.
//!
//! Nothing here waits a fixed time for the invocation: the read that must see it finished is
//! the first one after the send. The registration span before it is a stored due instant, so
//! a case LOOKS AGAIN until the node is registered or a generous deadline passes, and
//! nothing asserts on elapsed time.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_managed_node_registration::{
    create_profile, emulator, image_id, node_when_registered, Grant, Profile, AL2023_PARAMETER,
    EC2_PRINCIPAL,
};
use crate::parameter_store::REGION;
use crate::patch_group_state_of_launched_nodes::{
    baseline_for_group, count, launch_tagged, ssm_ok, PATCH_DOCUMENT, PATCH_STEP,
};

/// The public Systems Manager parameters the rows' image ids are resolved through, from the
/// namespaces this endpoint publishes them under
/// ([`crate::public_amazon_linux_alias_namespace`] and
/// [`crate::published_parameters_in_every_region`] enumerate the leaves).
const AL2_PARAMETER: &str = "/aws/service/ami-amazon-linux-latest/amzn2-ami-hvm-x86_64-gp2";
const WINDOWS_PARAMETER: &str =
    "/aws/service/ami-windows-latest/Windows_Server-2022-English-Full-Base";

/// The `OperatingSystem` values the rows name, from the modelled enum
/// (`smithy_query(query="shape",shape="OperatingSystem")`).
const AMAZON_LINUX_2: &str = "AMAZON_LINUX_2";
const AMAZON_LINUX_2023: &str = "AMAZON_LINUX_2023";
const WINDOWS: &str = "WINDOWS";

/// The two values the patch-baseline document's `Operation` parameter admits: "`Scan`: Patch
/// Manager scans the node and reports compliance … `Install`: Patch Manager installs missing
/// patches" (AWS Systems Manager User Guide, "About the AWS-RunPatchBaseline SSM document").
const SCAN: &str = "Scan";
const INSTALL: &str = "Install";

/// The terminal `CommandInvocationStatus` a run this endpoint performed ends in, and the
/// statuses of a run that has NOT finished
/// (`smithy_query(query="shape",shape="CommandInvocationStatus")`).
const SUCCESS: &str = "Success";
const RUNNING_STATUSES: &[&str] = &["Pending", "InProgress", "Delayed"];

/// The tag key whose value names a node's patch group, in the spelling that carries a space
/// ("the tag key must be `Patch Group` or `PatchGroup`", AWS Systems Manager User Guide,
/// "Add nodes to a patch group").
const PATCH_GROUP_TAG: &str = "Patch Group";

/// The document whose step the node's AGENT runs, which is the negative half of the rule.
const SHELL_DOCUMENT: &str = "AWS-RunShellScript";

/// Send the patch-baseline document to one node for `operation`, as the command id the send
/// minted — addressed by node id, or by the tag that names the node's patch group.
async fn send_patch_baseline(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    group: &str,
    operation: &str,
    by_id: bool,
) -> String {
    let body = if by_id {
        json!({
            "DocumentName": PATCH_DOCUMENT,
            "InstanceIds": [instance_id],
            "Parameters": { "Operation": [operation] },
        })
    } else {
        json!({
            "DocumentName": PATCH_DOCUMENT,
            "Targets": [{ "Key": format!("tag:{PATCH_GROUP_TAG}"), "Values": [group] }],
            "Parameters": { "Operation": [operation] },
        })
    };
    let sent = ssm_ok(router, case, "SendCommand", &body).await;
    // "Pending: The command hasn't been sent to any managed nodes" is the status the send
    // itself answers with, whatever it went on to perform.
    assert_eq!(
        sent["Command"]["Status"].as_str(),
        Some("Pending"),
        "case {case:?}: a send answers Pending, got {sent}"
    );
    sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a send reports a CommandId, got {sent}"))
        .to_string()
}

/// One `GetCommandInvocation` — the FIRST read of this invocation, with nothing waited for
/// in between.
async fn invocation(
    router: &MultiServiceRouter,
    case: &str,
    command_id: &str,
    instance_id: &str,
) -> Value {
    ssm_ok(
        router,
        case,
        "GetCommandInvocation",
        &json!({ "CommandId": command_id, "InstanceId": instance_id }),
    )
    .await
}

/// The high-level patch-compliance report this endpoint holds for `instance_id`, or
/// `Value::Null` for a node no patching operation has reported for.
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

/// One row: the node a patching operation runs on, the operation, and how the send addresses
/// it.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// The instance profile the row's node runs as, one per row.
    profile: &'static str,
    /// The public parameter the row's image id is resolved through.
    parameter: &'static str,
    /// The operating system of the baseline the row registers for its group, or `None` for a
    /// group with no registration at all — whose nodes are patched against the default
    /// baseline of their own operating system.
    registered_os: Option<&'static str>,
    /// The patch group the row's node is tagged into, one per row so the group reads do not
    /// mix.
    group: &'static str,
    /// The patching operation the send asks for.
    operation: &'static str,
    /// Whether the send names the node by id rather than describing it by its tag.
    by_id: bool,
}

/// The rows, each with its own profile, group and node.
fn rows() -> Vec<Case> {
    vec![
        Case {
            case: "a Scan of an Amazon Linux 2 node, addressed by id",
            profile: "finished-scan-al2",
            parameter: AL2_PARAMETER,
            registered_os: Some(AMAZON_LINUX_2),
            group: "finished-scan-al2-fleet",
            operation: SCAN,
            by_id: true,
        },
        Case {
            case: "an Install on an Amazon Linux 2023 node, addressed by its patch-group tag",
            profile: "finished-install-al2023",
            parameter: AL2023_PARAMETER,
            registered_os: Some(AMAZON_LINUX_2023),
            group: "finished-install-al2023-fleet",
            operation: INSTALL,
            by_id: false,
        },
        Case {
            case: "a Scan of a Windows node, addressed by id",
            profile: "finished-scan-windows",
            parameter: WINDOWS_PARAMETER,
            registered_os: Some(WINDOWS),
            group: "finished-scan-windows-fleet",
            operation: SCAN,
            by_id: true,
        },
        Case {
            case: "a Scan of a node whose group has no baseline registered at all",
            profile: "finished-scan-defaulted",
            parameter: AL2_PARAMETER,
            registered_os: None,
            group: "finished-scan-defaulted-fleet",
            operation: SCAN,
            by_id: false,
        },
    ]
}

/// RULE: the patch-baseline run a send performs is finished when that send answers, so the
/// FIRST read of its invocation reports the terminal `Success` and the compliance the run
/// reported is already served by the patch reads.
#[tokio::test]
async fn a_patch_baseline_run_is_finished_when_the_send_answers() {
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
        let image = image_id(&router, row.parameter).await;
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
        if let Some(operating_system) = row.registered_os {
            baseline_for_group(&router, case, operating_system, row.group).await;
        }

        let command_id =
            send_patch_baseline(&router, case, instance, row.group, row.operation, row.by_id).await;

        // THE assertion: the first read after the send, with nothing waited for.
        let read = invocation(&router, case, &command_id, instance).await;
        assert_eq!(
            read["Status"].as_str(),
            Some(SUCCESS),
            "case {case:?}: the first read after the send reports the run finished, got {read}"
        );
        assert_eq!(
            read["StatusDetails"].as_str(),
            Some(SUCCESS),
            "case {case:?}: the detailed status agrees with the status, got {read}"
        );
        assert_eq!(
            read["ResponseCode"].as_i64(),
            Some(0),
            "case {case:?}: the step that performed the run succeeded, got {read}"
        );
        assert_eq!(
            read["PluginName"].as_str(),
            Some(PATCH_STEP),
            "case {case:?}: the invocation names the step that ran, got {read}"
        );
        // "If the plugin hasn't started to run, the string is empty"
        // (`GetCommandInvocationResult$ExecutionStartDateTime`): a finished invocation
        // reports the window it ran in.
        for member in ["ExecutionStartDateTime", "ExecutionEndDateTime"] {
            assert!(
                read[member].as_str().is_some_and(|written| !written.is_empty()),
                "case {case:?}: a finished invocation reports {member}, got {read}"
            );
        }

        // …and the compliance that run reported is already the compliance the patch reads
        // serve, which is what makes the terminal status above a report of work that is done.
        let reported = report(&router, case, instance).await;
        assert_eq!(
            reported["Operation"].as_str(),
            Some(row.operation),
            "case {case:?}: the report names the operation the send asked for, got {reported}"
        );
        assert_eq!(
            reported["PatchGroup"].as_str(),
            Some(row.group),
            "case {case:?}: the report names the group the node's tag names, got {reported}"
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
            "case {case:?}: the group holds the node the run reported for, got {group_state}"
        );
    }
}

/// RULE: an invocation whose work is still OUTSTANDING is not reported finished — the step a
/// node's agent runs is in flight until the instant the clock owes it, which is what makes
/// the terminal status above a statement about work that was actually performed rather than
/// a status every send hands out.
#[tokio::test]
async fn a_step_the_agent_runs_is_not_finished_when_the_send_answers() {
    let router = emulator();
    let profile = Profile {
        name: "in-flight-on-the-node",
        trusts: EC2_PRINCIPAL,
        grant: Grant::AwsManaged,
    };
    create_profile(&router, &profile).await;
    let image = image_id(&router, AL2023_PARAMETER).await;
    let case = "a shell script the node's agent runs";
    let instance = launch_tagged(&router, case, &image, profile.name, &[]).await;
    node_when_registered(&router, case, REGION, &instance).await;

    let sent = ssm_ok(
        &router,
        case,
        "SendCommand",
        &json!({
            "DocumentName": SHELL_DOCUMENT,
            "InstanceIds": [instance],
            "Parameters": { "commands": ["echo patched"] },
        }),
    )
    .await;
    let command_id = sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a send reports a CommandId, got {sent}"))
        .to_string();

    let read = invocation(&router, case, &command_id, &instance).await;
    let status = read["Status"].as_str().unwrap_or_default();
    assert!(
        RUNNING_STATUSES.contains(&status),
        "case {case:?}: expected one of {RUNNING_STATUSES:?} while the step is in flight on \
         the node, got {read}"
    );
    assert_eq!(
        read["ResponseCode"].as_i64(),
        Some(-1),
        "case {case:?}: \"the command hasn't started running on the managed node\" is -1, \
         got {read}"
    );
}
