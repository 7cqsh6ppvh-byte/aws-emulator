// SPDX-License-Identifier: CC0-1.0

//! Patch Manager over nodes that registered THEMSELVES: an Amazon EC2 instance whose
//! instance profile lets the agent register, carrying a patch-group tag, is patched against
//! the baseline its group is registered with, and the patch-group read counts it.
//!
//! RULE under test: the patching operation a send of the published patch-baseline document
//! starts reaches every managed node the send resolves, whatever registered it — so a node
//! the emulator derived from an Amazon EC2 instance is patched against the baseline in force
//! for its group and operating system, its invocation reaches a terminal `Success`, and
//! `DescribePatchGroupState` counts that node under the group its "Patch Group" tag names
//! and counts no node under a group nothing was patched in.
//!
//! Every call goes through the wire a client uses: an `awsJson1_1` `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` for Systems Manager, an `ec2Query` form POST for
//! Amazon EC2 and an `awsQuery` form POST for IAM. Nothing reaches into a state struct: the
//! node under test is one the emulator derived from a launch, which is what this suite adds
//! beside `patch_baseline_runs.rs`, whose nodes are seeded.
//!
//! The rows differ along what the rule generalises over: how the send ADDRESSES the node (by
//! id, and by the tag that names its patch group), and which tag key spells that group
//! ("Patch Group" and "PatchGroup", the two keys the guide gives).
//!
//! Nothing here waits a fixed time: the registration and the invocation's move off
//! `Pending` are stored due instants, so a case LOOKS AGAIN until the condition holds or
//! [`DEADLINE`] passes, and nothing asserts on elapsed time.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_managed_node_registration::{
    create_profile, ec2, element, emulator, image_id, node_when_registered, Grant, Profile,
    AL2023_PARAMETER, DEADLINE, EC2_PRINCIPAL, GRANTS_REGISTRATION, POLL_PAUSE,
};
use crate::parameter_store::{call_in_region, REGION};

/// The Command document Patch Manager publishes, which exists without anybody creating it.
pub(crate) const PATCH_DOCUMENT: &str = "AWS-RunPatchBaseline";

/// The step of that document that performs the patching operation, which is what the
/// invocation reports as its `PluginName`.
pub(crate) const PATCH_STEP: &str = "PatchBaseline";

/// The `OperatingSystem` a node launched from the Amazon Linux 2023 image is patched
/// against: the distribution the published NAME of that image names.
const OPERATING_SYSTEM: &str = "AMAZON_LINUX_2023";

/// The `PingStatus` of a node whose agent is reporting.
const ONLINE: &str = "Online";

/// The statuses an invocation can carry before it has finished, which a poll looks past
/// (`smithy_query(query="shape", shape="CommandInvocationStatus")`).
const RUNNING_STATUSES: &[&str] = &["Pending", "InProgress", "Delayed"];

/// A patch group nothing is tagged into and no baseline is registered for, so the read of it
/// is the negative half of the rule.
pub(crate) const UNUSED_GROUP: &str = "never-patched-fleet";

/// One Systems Manager operation that must be served, as its parsed body.
pub(crate) async fn ssm_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = call_in_region(router, REGION, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to be served, got {status} with {parsed}"
    );
    parsed
}

/// Launch one instance running as `profile` and carrying `tags`, through Amazon EC2's own
/// `RunInstances`, as the instance id that service answered.
///
/// Every key and value travels in the form body as written, so a case writes none of `&`,
/// `=`, `+` or `%` — a SPACE is percent-encoded here, because one of the two patch-group tag
/// keys carries one.
pub(crate) async fn launch_tagged(
    router: &MultiServiceRouter,
    case: &str,
    image: &str,
    profile: &str,
    tags: &[(&str, &str)],
) -> String {
    let mut parameters: Vec<(String, String)> = vec![
        ("ImageId".to_string(), image.to_string()),
        ("MinCount".to_string(), "1".to_string()),
        ("MaxCount".to_string(), "1".to_string()),
        ("IamInstanceProfile.Name".to_string(), profile.to_string()),
        (
            "TagSpecification.1.ResourceType".to_string(),
            "instance".to_string(),
        ),
    ];
    for (index, (key, value)) in tags.iter().enumerate() {
        let entry = index + 1;
        parameters.push((
            format!("TagSpecification.1.Tag.{entry}.Key"),
            key.replace(' ', "%20"),
        ));
        parameters.push((
            format!("TagSpecification.1.Tag.{entry}.Value"),
            value.replace(' ', "%20"),
        ));
    }
    let borrowed: Vec<(&str, &str)> = parameters
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (status, body) = ec2(router, REGION, "RunInstances", &borrowed).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must launch, got {status} with {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reports an instance id: {body}"))
}

/// Create a baseline of `operating_system` approving every patch published for it, and
/// register it for `group` — the pairing that decides which baseline the group's nodes of that
/// operating system are patched against — as the id the create minted.
pub(crate) async fn baseline_for_group(
    router: &MultiServiceRouter,
    case: &str,
    operating_system: &str,
    group: &str,
) -> String {
    let created = ssm_ok(
        router,
        case,
        "CreatePatchBaseline",
        &json!({
            "Name": format!("Group.{}", group.replace(' ', "-")),
            "OperatingSystem": operating_system,
            "ApprovalRules": {
                "PatchRules": [{
                    "PatchFilterGroup": {
                        "PatchFilters": [{ "Key": "PRODUCT", "Values": ["*"] }],
                    },
                    "ApproveAfterDays": 0,
                    "ComplianceLevel": "CRITICAL",
                    "EnableNonSecurity": true,
                }],
            },
        }),
    )
    .await;
    let baseline_id = created["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create reports a BaselineId, got {created}"))
        .to_string();
    let registered = ssm_ok(
        router,
        case,
        "RegisterPatchBaselineForPatchGroup",
        &json!({ "BaselineId": baseline_id, "PatchGroup": group }),
    )
    .await;
    assert_eq!(
        registered["BaselineId"].as_str(),
        Some(baseline_id.as_str()),
        "case {case:?}: the register reports the baseline it registered, got {registered}"
    );
    baseline_id
}

/// The invocation of `command_id` on `instance_id`, looked at again until it has left the
/// statuses of a run that has not finished.
pub(crate) async fn invocation_when_finished(
    router: &MultiServiceRouter,
    case: &str,
    command_id: &str,
    instance_id: &str,
) -> Value {
    let until = Instant::now() + DEADLINE;
    loop {
        let read = ssm_ok(
            router,
            case,
            "GetCommandInvocation",
            &json!({ "CommandId": command_id, "InstanceId": instance_id }),
        )
        .await;
        let status = read["Status"].as_str().unwrap_or_default().to_string();
        if !RUNNING_STATUSES.contains(&status.as_str()) {
            return read;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the invocation of {command_id} on {instance_id} to \
             finish, and it stayed {status:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// An `i32` member of a reported patch-group state, which every count of that read is.
pub(crate) fn count(case: &str, body: &Value, member: &str) -> i64 {
    body[member]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: expected {member} to be a count, got {body}"))
}

/// One row: how the send addresses the node, and which tag key spells its patch group.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// The instance profile the row's instance runs as.
    profile: &'static str,
    /// The tag key naming the patch group — one of the two the guide gives.
    tag_key: &'static str,
    /// The patch group the row's node belongs to, one per row so the group reads do not mix.
    group: &'static str,
    /// Whether the send names the node by id rather than describing it by that tag.
    by_id: bool,
}

/// The rows, each with its own profile, group and instance.
fn rows() -> Vec<Case> {
    vec![
        Case {
            case: "a send naming the node, whose group is tagged \"Patch Group\"",
            profile: "patched-by-id",
            tag_key: "Patch Group",
            group: "launched-fleet",
            by_id: true,
        },
        Case {
            case: "a send describing the node by its patch-group tag, spelled \"PatchGroup\"",
            profile: "patched-by-tag",
            tag_key: "PatchGroup",
            group: "tagged-fleet",
            by_id: false,
        },
        Case {
            case: "a send describing the node by the tag key that carries a space",
            profile: "patched-by-spaced-tag",
            tag_key: "Patch Group",
            group: "spaced-fleet",
            by_id: false,
        },
    ]
}

/// RULE: a managed node the emulator derived from an Amazon EC2 instance is patched like any
/// other — the send reaches it, the run reports its compliance against the baseline its
/// patch group is registered with, and the patch-group read counts it.
#[tokio::test]
async fn a_launched_node_is_patched_against_its_groups_baseline() {
    let router = emulator();
    let table = rows();
    for row in &table {
        create_profile(
            &router,
            &Profile {
                name: row.profile,
                trusts: EC2_PRINCIPAL,
                grant: Grant::Inline(GRANTS_REGISTRATION),
            },
        )
        .await;
    }
    let image = image_id(&router, AL2023_PARAMETER).await;

    // Launch every row first, so the registration spans run side by side.
    let mut launched: Vec<String> = Vec::new();
    for row in &table {
        launched.push(
            launch_tagged(
                &router,
                row.case,
                &image,
                row.profile,
                &[(row.tag_key, row.group)],
            )
            .await,
        );
    }

    for (row, instance) in table.iter().zip(&launched) {
        let case = row.case;
        let reported = node_when_registered(&router, case, REGION, instance).await;
        assert_eq!(
            reported["PingStatus"].as_str(),
            Some(ONLINE),
            "case {case:?}: expected the node of {instance} to be {ONLINE}, got {reported}"
        );

        let baseline_id = baseline_for_group(&router, case, OPERATING_SYSTEM, row.group).await;

        // The send, in the form this row addresses the node by.
        let send = if row.by_id {
            json!({
                "DocumentName": PATCH_DOCUMENT,
                "InstanceIds": [instance],
                "Parameters": { "Operation": ["Scan"] },
            })
        } else {
            json!({
                "DocumentName": PATCH_DOCUMENT,
                "Targets": [{ "Key": format!("tag:{}", row.tag_key), "Values": [row.group] }],
                "Parameters": { "Operation": ["Scan"] },
            })
        };
        let sent = ssm_ok(&router, case, "SendCommand", &send).await;
        let command_id = sent["Command"]["CommandId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a send reports a CommandId, got {sent}"))
            .to_string();

        let invocation = invocation_when_finished(&router, case, &command_id, instance).await;
        assert_eq!(
            invocation["Status"].as_str(),
            Some("Success"),
            "case {case:?}: expected the scan on {instance} to succeed, got {invocation}"
        );
        assert_eq!(
            invocation["PluginName"].as_str(),
            Some(PATCH_STEP),
            "case {case:?}: the invocation names the step that ran, got {invocation}"
        );

        // The node's own report, which is what the group read aggregates.
        let state = ssm_ok(
            &router,
            case,
            "DescribeInstancePatchStates",
            &json!({ "InstanceIds": [instance] }),
        )
        .await;
        let report = state["InstancePatchStates"]
            .as_array()
            .and_then(|states| states.first().cloned())
            .unwrap_or(Value::Null);
        assert_eq!(
            report["PatchGroup"].as_str(),
            Some(row.group),
            "case {case:?}: the report names the group the node's tag names, got {report}"
        );
        assert_eq!(
            report["BaselineId"].as_str(),
            Some(baseline_id.as_str()),
            "case {case:?}: the run is performed against the baseline the group is \
             registered with, got {report}"
        );
        let missing = count(case, &report, "MissingCount");
        assert!(
            missing > 0,
            "case {case:?}: a scan against a baseline approving every patch reports the \
             approved patches missing, got {report}"
        );

        // The patch-group read counts that node under its group.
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
            "case {case:?}: the group holds the one node that was patched in it, got \
             {group_state}"
        );
        assert_eq!(
            count(case, &group_state, "InstancesWithMissingPatches"),
            1,
            "case {case:?}: that node's report carries missing patches, got {group_state}"
        );
    }

    // A group no node is tagged into and nothing has been patched in holds no node, which is
    // what makes the counts above a count of the group's own nodes.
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
