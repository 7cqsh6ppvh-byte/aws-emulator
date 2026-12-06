// SPDX-License-Identifier: CC0-1.0

//! What the REPLACEMENT of an `AWS::EC2::Volume` leaves in Amazon EC2 for each
//! `UpdateReplacePolicy` its declaration carries, driven over the assembled emulator the way a
//! client drives it.
//!
//! RULE: **a resource type that supports snapshots is snapshotted by CloudFormation BEFORE the
//! resource is removed whenever the attribute governing that removal says `Snapshot` — the
//! `DeletionPolicy` of a stack deletion, and the `UpdateReplacePolicy` of the superseded half of
//! a replacement — and where the owning service takes that snapshot through a call of ITS OWN
//! rather than as a member of its delete, CloudFormation makes that call, so the removal leaves
//! EXACTLY ONE snapshot of the removed resource, held by the service that owns it, reported by
//! that service's own reads, carrying the facts of THAT resource and settling in the state that
//! service's clock owes it.** The attribute's other values are the same rule's other half:
//! `Retain` keeps the superseded resource without deleting it or its contents, so nothing is
//! snapshotted and nothing is deleted, and `Delete` — the documented default, and what a
//! declaration stating no policy gets — takes the superseded resource and its contents away,
//! leaving neither it nor a snapshot of it.
//!
//! The stack-deletion driver of that rule is pinned by
//! `cloudformation_ec2_volume_snapshot_deletion_policy.rs`, whose router, query wires and volume
//! and snapshot reads this suite calls rather than writing a second copy of; what is its own is
//! the UPDATE that drives the same rule from the other attribute. Both reach Amazon EC2 the same
//! way: `ec2:DeleteVolume` models only `VolumeId`
//! (`smithy_query(query="operation",operation="DeleteVolume",model_path="services/\
//! service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json")`), so the
//! snapshot cannot ride on the delete; it is an `ec2:CreateSnapshot` of the volume, whose
//! `Snapshot` output reports `VolumeId`, `VolumeSize`, `State` and `Progress` read off the source
//! volume and that service's clock.
//!
//! What replaces each volume is the ZONE it is declared in: an Amazon EBS volume keeps the zone
//! it is in, so `AvailabilityZone` is a create-only property and a declaration naming another
//! zone asks for a different volume. The zone travels as a template PARAMETER, so one update of
//! one template replaces every row at once.
//!
//! The rows differ along what the rule generalises over: the attribute the declaration carries
//! (`Snapshot`, `Retain`, `Delete`, and none at all, which is the catalog `UpdateReplacePolicy`
//! documents), the volume's size and its volume type. Two snapshotted volumes of DIFFERENT sizes
//! sit in the same stack, so a snapshot reported with a sibling's size, or of an id nothing was
//! taken of, fails a row — and the account's whole snapshot listing is compared against exactly
//! the snapshots the attributes asked for, so a snapshot of a volume no attribute covered fails
//! the suite.

use std::collections::BTreeSet;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery XML element readers this crate writes ONCE (`tests/all/query_wire.rs`): "Nothing
// new should write another one — call this module."
use super::query_wire::{element, elements, opt_element, outputs_of};
// ...and the router, the two query wires and the volume and snapshot reads the suite that drives
// this same rule from a stack DELETION writes once, for the same reason: a suite that reads a
// volume or a snapshot its own way asserts something slightly different from the one beside it.
use super::cloudformation_ec2_volume_snapshot_deletion_policy::{
    build_router, cloudformation, describe_volume, ec2, every_snapshot_of_the_account,
    settled_status, snapshot_by_id, snapshot_ids_of, snapshots_settled, POLL_INTERVAL,
    SETTLE_BUDGET, SNAPSHOT_PROGRESS_COMPLETED, VOLUME_AVAILABLE,
};

/// The stack every row is declared in, and the template parameter its zone travels as.
const STACK_NAME: &str = "volume-replacement-policies";
const ZONE_PARAMETER: &str = "Az";

/// Amazon EC2's error code for a volume it does not hold, which is what a read of a volume a
/// replacement took away is refused with.
const INVALID_VOLUME_NOT_FOUND: &str = "InvalidVolume.NotFound";

/// One row: the volume a declaration states, the `UpdateReplacePolicy` it carries, and what the
/// replacement has to leave behind in Amazon EC2 for the volume it superseded.
struct ReplaceRow {
    case: &'static str,
    /// The logical id the volume is declared under; its physical id is published as
    /// `<logical>Id`.
    logical: &'static str,
    /// `Size`, in GiB — inside the range the volume type publishes (source: `CreateVolume`'s
    /// `Size` member, "gp2: 1 - 16,384 GiB gp3: 1 - 65,536 GiB").
    size: u32,
    /// `VolumeType` — one of the catalog `CreateVolume`'s `VolumeType` admits
    /// (`smithy_query(query="shape",shape="VolumeType")`).
    volume_type: &'static str,
    /// The `UpdateReplacePolicy` the declaration carries, or `None` for one that states none.
    policy: Option<&'static str>,
    /// How many snapshots OF THE SUPERSEDED VOLUME the replacement must leave.
    snapshots: usize,
    /// Whether Amazon EC2 still holds the superseded volume afterwards.
    keeps_the_old_volume: bool,
}

/// The class the rule covers: the values an `UpdateReplacePolicy` takes on a snapshot-supporting
/// type, over volumes that differ in size and in volume type — so a snapshot reported with a
/// sibling's facts fails its row.
const REPLACE_ROWS: &[ReplaceRow] = &[
    ReplaceRow {
        case: "a 1 GiB gp3 volume replaced under UpdateReplacePolicy Snapshot",
        logical: "SnapVol",
        size: 1,
        volume_type: "gp3",
        policy: Some("Snapshot"),
        snapshots: 1,
        keeps_the_old_volume: false,
    },
    ReplaceRow {
        case: "a 4 GiB gp2 volume replaced under UpdateReplacePolicy Snapshot, beside a smaller \
               snapshotted sibling",
        logical: "BigSnapVol",
        size: 4,
        volume_type: "gp2",
        policy: Some("Snapshot"),
        snapshots: 1,
        keeps_the_old_volume: false,
    },
    ReplaceRow {
        case: "a 2 GiB gp3 volume replaced under UpdateReplacePolicy Retain",
        logical: "KeepVol",
        size: 2,
        volume_type: "gp3",
        policy: Some("Retain"),
        snapshots: 0,
        keeps_the_old_volume: true,
    },
    ReplaceRow {
        case: "a 3 GiB gp3 volume replaced under UpdateReplacePolicy Delete",
        logical: "DropVol",
        size: 3,
        volume_type: "gp3",
        policy: Some("Delete"),
        snapshots: 0,
        keeps_the_old_volume: false,
    },
    ReplaceRow {
        case: "a 1 GiB gp3 volume stating no UpdateReplacePolicy, which is the documented \
               default",
        logical: "PlainVol",
        size: 1,
        volume_type: "gp3",
        policy: None,
        snapshots: 0,
        keeps_the_old_volume: false,
    },
];

/// The output key a row's volume id is published under.
fn output_key(row: &ReplaceRow) -> String {
    format!("{}Id", row.logical)
}

/// The template the suite deploys and then updates: one `AWS::EC2::Volume` per row, each in the
/// zone the PARAMETER names — the create-only property whose change replaces the volume — and
/// each publishing the id Amazon EC2 minted for it ("Ref returns the volume ID").
fn template() -> Value {
    let mut resources = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    for row in REPLACE_ROWS {
        let mut declaration = json!({
            "Type": "AWS::EC2::Volume",
            "Properties": {
                "AvailabilityZone": { "Ref": ZONE_PARAMETER },
                "Size": row.size,
                "VolumeType": row.volume_type,
            },
        });
        if let Some(policy) = row.policy {
            declaration["UpdateReplacePolicy"] = json!(policy);
        }
        resources.insert(row.logical.to_string(), declaration);
        outputs.insert(output_key(row), json!({ "Value": { "Ref": row.logical } }));
    }
    json!({
        "Parameters": { ZONE_PARAMETER: { "Type": "String" } },
        "Resources": resources,
        "Outputs": outputs,
    })
}

/// The zones Amazon EC2 reports as `available`, which is where the volumes are declared: the
/// zones come from the service rather than from constants, so the stack asks for ones this
/// emulator really serves.
async fn available_zones(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = ec2(
        router,
        "DescribeAvailabilityZones",
        &[("Filter.1.Name", "state"), ("Filter.1.Value.1", "available")],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected DescribeAvailabilityZones to succeed, got HTTP {status} with body {body}"
    );
    elements(&body, "zoneName")
}

/// The volume id the stack publishes for each row, read off its outputs.
async fn published_volume_ids(
    router: &MultiServiceRouter,
    case: &str,
    stack_id: &str,
) -> Vec<String> {
    let (status, described) =
        cloudformation(router, "DescribeStacks", &[("StackName", stack_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeStacks to succeed, got HTTP {status} with body \
         {described}"
    );
    let outputs = outputs_of(&described);
    REPLACE_ROWS
        .iter()
        .map(|row| {
            let key = output_key(row);
            let volume_id = outputs.get(&key).cloned().unwrap_or_default();
            assert!(
                volume_id.starts_with("vol-"),
                "case {case:?}: expected the stack to publish the volume id EC2 minted as {key}, \
                 got {outputs:?}"
            );
            volume_id
        })
        .collect()
}

/// Look again until Amazon EC2 holds no volume for `volume_id`, and answer the refusal's error
/// code. Waits for the CONDITION: the deadline is only the point past which the volume is taken
/// never to go away.
async fn volume_gone(router: &MultiServiceRouter, case: &str, volume_id: &str) -> String {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let (status, reported) = describe_volume(router, volume_id).await;
        if status == 400 {
            return opt_element(&reported, "Code").unwrap_or_default();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected Amazon EC2 to hold no volume for {volume_id}, the read \
             answered HTTP {status} with body {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn a_replacement_leaves_the_volume_snapshots_its_update_replace_policies_ask_for() {
    let router = build_router();
    let zones = available_zones(&router).await;
    assert!(
        zones.len() >= 2,
        "expected the Region to report at least two available zones, got {zones:?}"
    );
    let (declared_zone, replacement_zone) = (zones[0].clone(), zones[1].clone());
    let body_of_the_template = template().to_string();

    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK_NAME),
            ("TemplateBody", &body_of_the_template),
            ("Parameters.member.1.ParameterKey", ZONE_PARAMETER),
            ("Parameters.member.1.ParameterValue", &declared_zone),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected CreateStack to succeed, got HTTP {status} with body {created}"
    );
    let stack_id = element(&created, "StackId");
    let settled = settled_status(&router, "the create", &stack_id).await;
    assert_eq!(
        settled, "CREATE_COMPLETE",
        "expected the create to complete, got {settled:?}"
    );

    // The volumes the create produced: every assertion about what the replacement SUPERSEDED is
    // made against these.
    let superseded = published_volume_ids(&router, "the create", &stack_id).await;
    for (row, volume_id) in REPLACE_ROWS.iter().zip(&superseded) {
        let case = row.case;
        let (status, reported) = describe_volume(&router, volume_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected EC2 to hold {volume_id}, got HTTP {status} with body \
             {reported}"
        );
        let zone_reported = opt_element(&reported, "availabilityZone").unwrap_or_default();
        assert_eq!(
            zone_reported, declared_zone,
            "case {case:?}: expected {volume_id} to sit in the declared zone, got \
             {zone_reported:?}"
        );
        // The baseline: the snapshot an `UpdateReplacePolicy` leaves is the REPLACEMENT's, so no
        // snapshot of any volume exists before the update.
        let before = snapshot_ids_of(&router, case, volume_id).await;
        assert!(
            before.is_empty(),
            "case {case:?}: expected no snapshot of {volume_id} before the replacement, got \
             {before:?}"
        );
    }

    // The update that replaces every row: the same template, asked for in ANOTHER zone, which is
    // a create-only property of the type.
    let (status, updated) = cloudformation(
        &router,
        "UpdateStack",
        &[
            ("StackName", &stack_id),
            ("TemplateBody", &body_of_the_template),
            ("Parameters.member.1.ParameterKey", ZONE_PARAMETER),
            ("Parameters.member.1.ParameterValue", &replacement_zone),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected UpdateStack to succeed, got HTTP {status} with body {updated}"
    );
    let settled = settled_status(&router, "the update", &stack_id).await;
    assert_eq!(
        settled, "UPDATE_COMPLETE",
        "expected the update to complete, got {settled:?}"
    );

    // What the stack holds NOW: one new volume per row, each a volume of its own in the zone the
    // update asked for, at the size its declaration states.
    let replacements = published_volume_ids(&router, "the update", &stack_id).await;
    let mut distinct: BTreeSet<&String> = BTreeSet::new();
    for (row, volume_id) in REPLACE_ROWS.iter().zip(&replacements) {
        let case = row.case;
        assert!(
            distinct.insert(volume_id),
            "case {case:?}: expected one replacement volume of its own per row, got \
             {replacements:?}"
        );
        let (status, reported) = describe_volume(&router, volume_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected EC2 to hold the replacement {volume_id}, got HTTP {status} \
             with body {reported}"
        );
        let zone_reported = opt_element(&reported, "availabilityZone").unwrap_or_default();
        assert_eq!(
            zone_reported, replacement_zone,
            "case {case:?}: expected the replacement {volume_id} to sit in the zone the update \
             asked for, got {zone_reported:?}"
        );
        let size = opt_element(&reported, "size").unwrap_or_default();
        assert_eq!(
            size,
            row.size.to_string(),
            "case {case:?}: expected the replacement {volume_id} to carry the declared size, got \
             {size:?}"
        );
    }
    for (row, (old, new)) in REPLACE_ROWS
        .iter()
        .zip(superseded.iter().zip(&replacements))
    {
        assert_ne!(
            old, new,
            "case {:?}: expected the update to replace {old} rather than keep it, got {new}",
            row.case
        );
    }

    // ...and what the replacement left in the service that OWNS the data: the snapshots the
    // attributes asked for, each a snapshot of ITS OWN superseded volume, settling in the state
    // that service's clock owes it. The snapshotted rows are read first, so the rows that must
    // have NO snapshot are judged once every snapshot this cleanup took has already arrived.
    let mut left_behind: BTreeSet<String> = BTreeSet::new();
    for (row, volume_id) in REPLACE_ROWS.iter().zip(&superseded) {
        if row.snapshots == 0 {
            continue;
        }
        let case = row.case;
        let reported = snapshots_settled(&router, case, volume_id, row.snapshots).await;
        for snapshot in &reported {
            assert!(
                snapshot.snapshot_id.starts_with("snap-"),
                "case {case:?}: expected the snapshot to carry the id EC2 minted, got \
                 {snapshot:?}"
            );
            assert_eq!(
                &snapshot.volume_id, volume_id,
                "case {case:?}: expected the snapshot to name the volume it was taken of, got \
                 {snapshot:?}"
            );
            assert_eq!(
                snapshot.volume_size,
                row.size.to_string(),
                "case {case:?}: expected the snapshot to report {volume_id}'s own size ({}), got \
                 {snapshot:?}",
                row.size
            );
            assert_eq!(
                snapshot.progress, SNAPSHOT_PROGRESS_COMPLETED,
                "case {case:?}: expected the completed snapshot's progress, got {snapshot:?}"
            );
            assert!(
                snapshot.start_time.contains('T'),
                "case {case:?}: expected the snapshot to carry the instant it started, got \
                 {snapshot:?}"
            );
            left_behind.insert(snapshot.snapshot_id.clone());
        }
        // A read of a snapshot changes nothing about it: the second read agrees with the first.
        for snapshot in &reported {
            let again = snapshot_by_id(&router, case, &snapshot.snapshot_id).await;
            assert_eq!(
                &again, snapshot,
                "case {case:?}: expected two reads of {} to agree, got {snapshot:?} then \
                 {again:?}",
                snapshot.snapshot_id
            );
        }
    }
    for (row, volume_id) in REPLACE_ROWS.iter().zip(&superseded) {
        if row.snapshots > 0 {
            continue;
        }
        let case = row.case;
        let after = snapshot_ids_of(&router, case, volume_id).await;
        assert!(
            after.is_empty(),
            "case {case:?}: expected the replacement to leave no snapshot of the superseded \
             {volume_id}, got {after:?}"
        );
    }
    // No snapshot is taken of the volume the stack now HOLDS: what the attribute covers is the
    // half the replacement removed.
    for (row, volume_id) in REPLACE_ROWS.iter().zip(&replacements) {
        let case = row.case;
        let taken = snapshot_ids_of(&router, case, volume_id).await;
        assert!(
            taken.is_empty(),
            "case {case:?}: expected no snapshot of the replacement volume {volume_id}, got \
             {taken:?}"
        );
    }

    // Exactly those snapshots and no others, so none was invented for a volume no attribute
    // covered.
    let held = every_snapshot_of_the_account(&router, "the whole account").await;
    assert_eq!(
        held, left_behind,
        "expected the account to hold exactly the snapshots the attributes asked for, got \
         {held:?}"
    );

    // ...and what the replacement left of each superseded VOLUME: `Retain` keeps it, usable and
    // exactly as it was; every other attribute takes it away, so a read of it is refused as not
    // found.
    for (row, volume_id) in REPLACE_ROWS.iter().zip(&superseded) {
        let case = row.case;
        if row.keeps_the_old_volume {
            let (status, reported) = describe_volume(&router, volume_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the retained {volume_id} to still be held by EC2, got \
                 HTTP {status} with body {reported}"
            );
            let state = opt_element(&reported, "status").unwrap_or_default();
            assert_eq!(
                state, VOLUME_AVAILABLE,
                "case {case:?}: expected the retained {volume_id} to still be usable, got \
                 {state:?}"
            );
            let size = opt_element(&reported, "size").unwrap_or_default();
            assert_eq!(
                size,
                row.size.to_string(),
                "case {case:?}: expected the retained {volume_id} to keep its own size, got \
                 {size:?}"
            );
        } else {
            let code = volume_gone(&router, case, volume_id).await;
            assert_eq!(
                code, INVALID_VOLUME_NOT_FOUND,
                "case {case:?}: expected the superseded {volume_id} to be refused as not found, \
                 got {code:?}"
            );
        }
    }
}
