// SPDX-License-Identifier: CC0-1.0

//! What a Patch Manager scan reports about a LIVE machine: the compliance a scan gathers is
//! read off the node's own package database.
//!
//! RULE under test: a patching operation reports a managed node's state against the baseline
//! in force from what that node itself holds — the published updates the image its machine
//! came up from already shipped, together with the ones an install run has put on it since —
//! so a patch the node's package database holds is reported installed and only one it does not
//! hold is reported missing, and the per-state tally of `DescribeInstancePatches` is exactly
//! the per-state counters of `DescribeInstancePatchStates`.
//!
//! The rows differ along what the rule generalises over: WHEN the machine's image was built,
//! which is what decides how much of the catalogue the node already holds —
//!
//! * a machine that came up from the published Amazon Linux 2023 build, whose image was built
//!   out of its vendor's repositories as they stood then: it holds what that build shipped;
//! * a machine that came up from an AMI of this account built from that same instance NOW, so
//!   its package database is as new as the catalogue: it holds every published update, with
//!   nothing missing;
//! * a machine whose image this endpoint holds none of, which is the one case where there is
//!   no package database to read: it holds nothing, which is reported rather than invented.
//!
//! Every call goes through the wire a client uses — an `awsJson1_1` `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` for Systems Manager, an `ec2Query` form POST for
//! Amazon EC2 and an `awsQuery` form POST for IAM — so every node here is one the emulator
//! derived from a launch and nothing reaches into a state struct. The figures asserted are
//! computed from what the emulator itself reports through both patch reads.
//!
//! Nothing waits a fixed time: the instance's move to `running`, the node's registration and
//! the invocation's move off `Pending` are stored due instants, so a case LOOKS AGAIN until the
//! condition holds or a generous deadline passes, and nothing asserts on elapsed time.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ec2_managed_node_registration::{
    create_profile, ec2, element, emulator, image_id, node_when_registered, Grant, Profile,
    AL2023_PARAMETER, DEADLINE, EC2_PRINCIPAL, POLL_PAUSE,
};
use crate::parameter_store::REGION;
use crate::patch_group_state_of_launched_nodes::{
    baseline_for_group, count, invocation_when_finished, launch_tagged, ssm_ok, PATCH_DOCUMENT,
};

/// The `OperatingSystem` every node here is patched against: the distribution the published
/// name of the Amazon Linux 2023 builds names, which is also the release this crate falls back
/// to for a node whose image it holds none of
/// (`state::patch_runs::FALLBACK_LINUX_OPERATING_SYSTEM`) — so all three rows are compared
/// against one catalogue.
const OPERATING_SYSTEM: &str = "AMAZON_LINUX_2023";

/// The tag key whose value names a node's patch group ("the tag key must be `Patch Group` or
/// `PatchGroup`", AWS Systems Manager User Guide, "Add nodes to a patch group").
const PATCH_GROUP_TAG: &str = "Patch Group";

/// The instance profile every node here runs as, carrying the AWS-managed policy a client
/// attaches for Patch Manager.
const PROFILE: &str = "package-database-scan";

/// A well-formed AMI id this endpoint holds no image of, which is the row whose machine has no
/// package database to read at all.
const UNHELD_IMAGE: &str = "ami-00000000000000043";

/// The name the AMI this case builds from a running instance is created under. It starts with
/// the published Amazon Linux 2023 prefix, so the node launched from it is patched against the
/// same catalogue as the node launched from the published build.
const BUILT_NOW_IMAGE_NAME: &str = "al2023-ami-built-by-this-case-x86_64";

/// The state an Amazon EC2 instance has to be in to be imaged ("creates an Amazon EBS-backed
/// AMI from an Amazon EBS-backed instance that is either running or stopped", `CreateImage`).
const RUNNING: &str = "running";

/// The pairs that have to agree between the two patch reads: each modelled
/// `PatchComplianceDataState` value a record carries, and the counter of `InstancePatchState`
/// that is the summary of exactly those records
/// (`smithy_query(query="shape",shape="PatchComplianceDataState")`,
/// `smithy_query(query="shape",shape="InstancePatchState")`).
const TALLIED: &[(&str, &str)] = &[
    ("INSTALLED", "InstalledCount"),
    ("INSTALLED_OTHER", "InstalledOtherCount"),
    ("INSTALLED_PENDING_REBOOT", "InstalledPendingRebootCount"),
    ("INSTALLED_REJECTED", "InstalledRejectedCount"),
    ("MISSING", "MissingCount"),
    ("NOT_APPLICABLE", "NotApplicableCount"),
    ("FAILED", "FailedCount"),
    ("AVAILABLE_SECURITY_UPDATE", "AvailableSecurityUpdateCount"),
];

/// The states that say the patch IS on the machine, which is what the node's own package
/// database decides (`state::instance_patches::INSTALLED_STATES`).
const INSTALLED_STATES: &[&str] = &[
    "INSTALLED",
    "INSTALLED_OTHER",
    "INSTALLED_PENDING_REBOOT",
    "INSTALLED_REJECTED",
];

/// Look again until Amazon EC2 reports `instance_id` as [`RUNNING`], so it can be imaged.
async fn when_running(router: &MultiServiceRouter, case: &str, instance_id: &str) {
    let until = Instant::now() + DEADLINE;
    loop {
        let (status, body) = ec2(
            router,
            REGION,
            "DescribeInstances",
            &[("InstanceId.1", instance_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeInstances({instance_id}) must answer, got {status} with \
             {body}"
        );
        let reported = element(&body, "instanceState").unwrap_or_default();
        if body.contains(&format!("<name>{RUNNING}</name>")) {
            return;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected {instance_id} to reach {RUNNING}, and it stayed \
             {reported:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Create an AMI of the machine `instance_id` is running, through Amazon EC2's own
/// `CreateImage`, as the image id that service answered. Its `CreationDate` is the instant of
/// this call, so the package database it ships is the one that machine holds now.
async fn image_of_machine(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    name: &str,
) -> String {
    let (status, body) = ec2(
        router,
        REGION,
        "CreateImage",
        &[("InstanceId", instance_id), ("Name", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateImage of {instance_id} must be served, got {status} with {body}"
    );
    element(&body, "imageId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateImage reports an image id: {body}"))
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

/// Every patch record this endpoint holds for `instance_id`, following the read's own token so
/// the WHOLE record set is compared with the summary rather than its first page.
async fn records(router: &MultiServiceRouter, case: &str, instance_id: &str) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let mut token = Value::Null;
    loop {
        let mut request = json!({ "InstanceId": instance_id });
        if let Some(next) = token.as_str() {
            request["NextToken"] = json!(next);
        }
        let read = ssm_ok(router, case, "DescribeInstancePatches", &request).await;
        rows.extend(read["Patches"].as_array().cloned().unwrap_or_default());
        token = read["NextToken"].clone();
        if token.as_str().is_none() {
            return rows;
        }
        assert!(
            rows.len() < 10_000,
            "case {case:?}: the paged read must terminate, got {} records",
            rows.len()
        );
    }
}

/// The `KBId` of every record in one of `states`, which is how a record names the patch it is
/// about for an operating system whose patches carry no Knowledge Base id.
fn named_in(rows: &[Value], states: &[&str]) -> BTreeSet<String> {
    rows.iter()
        .filter(|row| {
            row["State"]
                .as_str()
                .is_some_and(|state| states.contains(&state))
        })
        .map(|row| row["KBId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// How many records of `rows` are in the state `state`.
fn tally(rows: &[Value], state: &str) -> i64 {
    i64::try_from(
        rows.iter()
            .filter(|row| row["State"].as_str() == Some(state))
            .count(),
    )
    .unwrap_or(i64::MAX)
}

/// One row: what its machine's image is, and the patch group its node is tagged into.
#[derive(Debug, Clone, Copy)]
struct Case {
    case: &'static str,
    /// The patch group the row's node belongs to, one per row so the group reads do not mix.
    group: &'static str,
}

/// What one row's scan reported, as both reads report it.
struct Scanned {
    case: &'static str,
    /// The high-level report.
    report: Value,
    /// Every per-patch record of that report.
    records: Vec<Value>,
}

impl Scanned {
    /// The patches the node is reported as HOLDING, by the id each record names.
    fn installed(&self) -> BTreeSet<String> {
        named_in(&self.records, INSTALLED_STATES)
    }
}

/// Send a scan to `instance_id`, wait for the invocation to finish, and read both patch views
/// back. The baseline the node's group is registered with is the caller's to put in force.
async fn scan(router: &MultiServiceRouter, case: &'static str, instance_id: &str) -> Scanned {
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
    let command_id = sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a send reports a CommandId, got {sent}"))
        .to_string();
    let invocation = invocation_when_finished(router, case, &command_id, instance_id).await;
    assert_eq!(
        invocation["Status"].as_str(),
        Some("Success"),
        "case {case:?}: expected the scan on {instance_id} to succeed, got {invocation}"
    );
    Scanned {
        case,
        report: report(router, case, instance_id).await,
        records: records(router, case, instance_id).await,
    }
}

/// RULE: the per-state tally of the record set IS the summary's per-state counters, and both
/// are what the node's own package database holds — so a node whose machine came up from a
/// published image reports patches installed, a node imaged from a machine as it stands now
/// reports nothing missing, and a node whose image this endpoint holds none of reports nothing
/// installed.
#[tokio::test]
async fn a_patch_scan_reports_what_the_nodes_own_package_database_holds() {
    let router = emulator();
    create_profile(
        &router,
        &Profile {
            name: PROFILE,
            trusts: EC2_PRINCIPAL,
            // The AWS-managed policy a client attaches for this, which is how the documented
            // Patch Manager flow builds the profile.
            grant: Grant::AwsManaged,
        },
    )
    .await;

    let published = Case {
        case: "a machine that came up from the published Amazon Linux 2023 build",
        group: "package-database-published-fleet",
    };
    let built_now = Case {
        case: "a machine imaged from that running instance now",
        group: "package-database-built-now-fleet",
    };
    let unheld = Case {
        case: "a machine whose image this endpoint holds none of",
        group: "package-database-unheld-image-fleet",
    };

    // Launch the two machines whose images this endpoint holds the record of first, so their
    // registration spans run side by side.
    let published_image = image_id(&router, AL2023_PARAMETER).await;
    let on_published = launch_tagged(
        &router,
        published.case,
        &published_image,
        PROFILE,
        &[(PATCH_GROUP_TAG, published.group)],
    )
    .await;
    let on_unheld = launch_tagged(
        &router,
        unheld.case,
        UNHELD_IMAGE,
        PROFILE,
        &[(PATCH_GROUP_TAG, unheld.group)],
    )
    .await;

    // An AMI of the first machine as it stands NOW: an image is built out of the package
    // database of the machine it was taken from, so this one's is as new as the catalogue.
    when_running(&router, built_now.case, &on_published).await;
    let fresh_image = image_of_machine(
        &router,
        built_now.case,
        &on_published,
        BUILT_NOW_IMAGE_NAME,
    )
    .await;
    let on_built_now = launch_tagged(
        &router,
        built_now.case,
        &fresh_image,
        PROFILE,
        &[(PATCH_GROUP_TAG, built_now.group)],
    )
    .await;

    let mut scanned: Vec<Scanned> = Vec::new();
    for (row, instance) in [
        (published, &on_published),
        (built_now, &on_built_now),
        (unheld, &on_unheld),
    ] {
        node_when_registered(&router, row.case, REGION, instance).await;
        baseline_for_group(&router, row.case, OPERATING_SYSTEM, row.group).await;
        scanned.push(scan(&router, row.case, instance).await);
    }

    // Both views of every row agree, patch for patch: the summary's counters are the per-state
    // tally of the record set, and every record is counted exactly once.
    for row in &scanned {
        let case = row.case;
        assert!(
            !row.records.is_empty(),
            "case {case:?}: a scan against a baseline approving the published catalogue \
             reports a record per patch, got none and {}",
            row.report
        );
        let mut counted = 0;
        for (state, member) in TALLIED {
            let records = tally(&row.records, state);
            assert_eq!(
                count(case, &row.report, member),
                records,
                "case {case:?}: {member} is the tally of the records in {state}, got \
                 {records} such records and {}",
                row.report
            );
            counted += records;
        }
        assert_eq!(
            counted,
            i64::try_from(row.records.len()).unwrap_or(i64::MAX),
            "case {case:?}: every record is counted under exactly one state, got {} records \
             and {}",
            row.records.len(),
            row.report
        );
        // "The number of patches beyond the supported limit of NotApplicableCount that aren't
        // reported by name to Inventory" — every patch this run found is reported by name.
        assert_eq!(
            count(case, &row.report, "UnreportedNotApplicableCount"),
            0,
            "case {case:?}: every patch the run found is reported by name, got {}",
            row.report
        );
        // "The date/time the patch was installed on the managed node": a record that says the
        // patch is on the machine carries the instant it was installed, and one that says it
        // is not carries none.
        for record in &row.records {
            let state = record["State"].as_str().unwrap_or_default();
            let installed_time = record["InstalledTime"].as_f64().unwrap_or_default();
            assert_eq!(
                installed_time > 0.0,
                INSTALLED_STATES.contains(&state),
                "case {case:?}: a record in {state} carries the installation instant only \
                 when the patch is on the machine, got {record}"
            );
        }
    }

    let (published, built_now, unheld) = (&scanned[0], &scanned[1], &scanned[2]);

    // One catalogue and one approval configuration, so the record SET is the same for all
    // three machines: what the node's package database decides is which state each record is
    // in, not which patches are reported.
    for row in [built_now, unheld] {
        assert_eq!(
            row.records.len(),
            published.records.len(),
            "case {:?}: the record set is the baseline's effective patches, the same set as \
             for {:?}, got {} records against {}",
            row.case,
            published.case,
            row.records.len(),
            published.records.len()
        );
    }

    // A live machine holds the updates its image shipped, so a scan of one reports patches
    // INSTALLED — which is the whole of this suite.
    let held = published.installed();
    assert!(
        !held.is_empty(),
        "case {:?}: a machine that came up from a published image holds the updates that \
         build shipped, got {}",
        published.case,
        published.report
    );
    assert!(
        count(published.case, &published.report, "InstalledCount") > 0,
        "case {:?}: InstalledCount counts them, got {}",
        published.case,
        published.report
    );

    // A machine imaged from a running instance NOW was built out of the catalogue as it
    // stands, so it holds every published patch the baseline approves and misses none — and
    // what the older build holds is part of what it holds.
    let newer = built_now.installed();
    assert_eq!(
        count(built_now.case, &built_now.report, "MissingCount"),
        0,
        "case {:?}: a machine whose package database is as new as the catalogue misses \
         nothing, got {}",
        built_now.case,
        built_now.report
    );
    assert_eq!(
        newer.len(),
        built_now.records.len(),
        "case {:?}: every patch reported for it is one it holds, got {}",
        built_now.case,
        built_now.report
    );
    assert!(
        held.is_subset(&newer),
        "case {:?}: what an older build of the same distribution holds is part of what a \
         newer one holds, got {} against {}",
        built_now.case,
        newer.len(),
        held.len()
    );

    // ... and the one machine there is no package database to read holds nothing, which is
    // reported rather than invented.
    assert_eq!(
        count(unheld.case, &unheld.report, "InstalledCount"),
        0,
        "case {:?}: a machine this endpoint holds no image of holds none of the published \
         updates, got {}",
        unheld.case,
        unheld.report
    );
    assert!(
        unheld.installed().is_empty(),
        "case {:?}: no record of it says a patch is on the machine, got {}",
        unheld.case,
        unheld.report
    );
    assert!(
        count(unheld.case, &unheld.report, "MissingCount") > 0,
        "case {:?}: the patches the baseline approves are missing on it, got {}",
        unheld.case,
        unheld.report
    );
}

/// RULE: the package database a scan reads is a fact of the MACHINE, so scanning the same node
/// again reports the same patches installed — a read of the node's state neither grows nor
/// shrinks what it holds.
#[tokio::test]
async fn a_second_scan_of_the_same_machine_reports_the_same_patches_installed() {
    let case = "the same machine scanned twice";
    let group = "package-database-rescanned-fleet";
    let router = emulator();
    create_profile(
        &router,
        &Profile {
            name: PROFILE,
            trusts: EC2_PRINCIPAL,
            grant: Grant::AwsManaged,
        },
    )
    .await;
    let image = image_id(&router, AL2023_PARAMETER).await;
    let instance = launch_tagged(&router, case, &image, PROFILE, &[(PATCH_GROUP_TAG, group)]).await;
    node_when_registered(&router, case, REGION, &instance).await;
    baseline_for_group(&router, case, OPERATING_SYSTEM, group).await;

    let first = scan(&router, case, &instance).await;
    let again = scan(&router, case, &instance).await;
    assert!(
        !first.installed().is_empty(),
        "case {case:?}: the first scan must find what the machine holds, got {}",
        first.report
    );
    assert_eq!(
        again.installed(),
        first.installed(),
        "case {case:?}: the same machine holds the same patches, got {} against {}",
        again.report,
        first.report
    );
    assert_eq!(
        count(case, &again.report, "InstalledCount"),
        count(case, &first.report, "InstalledCount"),
        "case {case:?}: and the counters say so too, got {} against {}",
        again.report,
        first.report
    );
}
