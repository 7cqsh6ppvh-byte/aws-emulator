// SPDX-License-Identifier: CC0-1.0

//! Where a Lightsail INSTANCE SNAPSHOT is reported to live, and what a call that
//! takes one reports it acted on — driven over the wire.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk, the
//! handlers and the awsJson error envelope are all exercised rather than
//! bypassed.
//!
//! The rules under test:
//!
//! * an instance snapshot is held by a REGION and not by one Availability Zone
//!   of it, so `ResourceLocation$availabilityZone` names every zone of that
//!   Region (`all`) on every path that reports the snapshot's location — the
//!   record itself through either reader, the operation-log entry the create
//!   appends, the entry the delete appends, the log read back by resource name,
//!   and a snapshot made by COPYING one — while `regionName` stays the Region of
//!   the instance the snapshot was taken of. The zone of the SOURCE is the
//!   source's own: the instance keeps reporting it, and the snapshot names the
//!   source through `fromInstanceName` / `fromInstanceArn` instead.
//! * a call that acts on TWO resources answers one operation-log entry per
//!   resource: taking a snapshot appends one entry for the snapshot (located in
//!   the Region as a whole, detailing the source instance) and one for the
//!   instance (located in its own zone, detailing the new snapshot), both of the
//!   call's own `operationType`, both non-terminal until the clock settles the
//!   snapshot.
//!
//! The rows span what the rules generalise over: the Region and the zone within
//! it the source instance runs in — several Regions, and two different zones of
//! one of them, so the reported zone cannot be the source's by accident — the
//! source's blueprint and plan, and the form of the snapshot name.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

// The harness and the minted-id check this test target already exposes: a
// sibling suite drives the service through the same front door rather than
// standing up a second one.
use crate::disk_attachment::wait_for_instance_state;
use crate::instance_lifecycle::{is_uuid_shaped, Emulator};

/// The `availabilityZone` a record of a resource no single zone holds reports:
/// every zone of its Region (`crate::state::AVAILABILITY_ZONE_ALL`).
const EVERY_ZONE: &str = "all";

/// How long a case waits for a transition the clock owes. Generous on purpose:
/// the case waits for the CONDITION, and the deadline only stops a hang.
const WAIT: Duration = Duration::from_secs(30);

/// One snapshot the service must report, and the instance it is taken of.
struct Row {
    case: &'static str,
    region: &'static str,
    /// The zone of [`Row::region`] the SOURCE instance runs in — never the
    /// snapshot's own zone.
    zone: &'static str,
    instance_name: &'static str,
    /// A blueprint id this service publishes (`GetBlueprints`).
    blueprint_id: &'static str,
    /// A bundle id this service publishes (`GetBundles`).
    bundle_id: &'static str,
    snapshot_name: &'static str,
    /// The name the snapshot is COPIED to, within the same Region: a copy is an
    /// instance snapshot too, so it is held by the Region as a whole however
    /// the snapshot it was copied from was taken.
    copy_name: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a linux source in the first zone of us-west-2",
        region: "us-west-2",
        zone: "us-west-2a",
        instance_name: "zone-scope-linux",
        blueprint_id: "amazon_linux_2023",
        bundle_id: "nano_3_0",
        snapshot_name: "zone-scope-linux-snap",
        copy_name: "zone-scope-linux-snap-copy",
    },
    Row {
        case: "a second source in ANOTHER zone of the same Region",
        region: "us-west-2",
        zone: "us-west-2c",
        instance_name: "zone_scope_second_zone",
        blueprint_id: "ubuntu_22_04",
        bundle_id: "micro_3_0",
        snapshot_name: "zone_scope_second_zone_snap_1",
        copy_name: "zone_scope_second_zone_snap_1_copy",
    },
    Row {
        case: "a windows source in eu-central-1",
        region: "eu-central-1",
        zone: "eu-central-1b",
        instance_name: "ZoneScopeWin2019",
        blueprint_id: "windows_server_2019",
        bundle_id: "medium_win_3_0",
        snapshot_name: "ZoneScopeWin2019-2026-11-27",
        copy_name: "ZoneScopeWin2019-2026-11-27-copy",
    },
    Row {
        case: "an application blueprint in ap-southeast-2",
        region: "ap-southeast-2",
        zone: "ap-southeast-2a",
        instance_name: "zone-scope-wordpress",
        blueprint_id: "wordpress",
        bundle_id: "small_3_0",
        snapshot_name: "s1",
        copy_name: "s2",
    },
];

/// The stored instance snapshot `name`, as `GetInstanceSnapshot` reports it in
/// `region`.
async fn snapshot(emulator: &Emulator, region: &str, name: &str) -> Value {
    emulator
        .ok_at(
            None,
            Some(region),
            "GetInstanceSnapshot",
            json!({"instanceSnapshotName": name}),
        )
        .await["instanceSnapshot"]
        .clone()
}

/// Poll `GetInstanceSnapshot` until the snapshot `name` reports `want`,
/// answering it. The transition is owed by the clock, not by the poll.
async fn wait_for_snapshot_state(
    emulator: &Emulator,
    region: &str,
    name: &str,
    want: &str,
) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        let reported = snapshot(emulator, region, name).await;
        if reported["state"].as_str() == Some(want) {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case waiting for '{want}' on {name}: expected it eventually, got {:?}",
            reported["state"]
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The entry of `name` in `GetInstanceSnapshots`, walking every page of the
/// listing in `region`.
async fn listed(emulator: &Emulator, region: &str, name: &str) -> Value {
    let mut token: Option<String> = None;
    let mut pages = 0;
    loop {
        let body = match &token {
            Some(token) => {
                emulator
                    .ok_at(
                        None,
                        Some(region),
                        "GetInstanceSnapshots",
                        json!({"pageToken": token}),
                    )
                    .await
            }
            None => {
                emulator
                    .ok_at(None, Some(region), "GetInstanceSnapshots", json!({}))
                    .await
            }
        };
        let page = body["instanceSnapshots"]
            .as_array()
            .unwrap_or_else(|| panic!("case listing {name}: expected an array, got {body:?}"))
            .clone();
        if let Some(found) = page
            .into_iter()
            .find(|entry| entry["name"].as_str() == Some(name))
        {
            return found;
        }
        pages += 1;
        assert!(pages < 100, "case listing {name}: the walk did not terminate");
        match body["nextPageToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => panic!("case listing {name}: the listing does not report it"),
        }
    }
}

/// Assert `record` is located in every zone of `region`.
fn assert_regional(case: &str, what: &str, region: &str, record: &Value) {
    assert_eq!(
        record["location"]["regionName"].as_str(),
        Some(region),
        "case {case}: expected {what} in {region}, got {:?}",
        record["location"]
    );
    assert_eq!(
        record["location"]["availabilityZone"].as_str(),
        Some(EVERY_ZONE),
        "case {case}: an instance snapshot is held by its Region, so expected {what} to name \
         every zone of it, got {:?}",
        record["location"]
    );
}

/// RULE: every path that reports an instance snapshot's location reports the
/// Region of the instance it was taken of and every zone of that Region, and the
/// create answers one entry per resource it acted on — the snapshot's, detailing
/// the source, and the source instance's, in its own zone, detailing the
/// snapshot.
#[tokio::test]
async fn an_instance_snapshot_is_reported_in_every_zone_of_its_region() {
    for row in ROWS {
        let emulator = Emulator::new();
        let case = row.case;

        emulator
            .ok_at(
                None,
                Some(row.region),
                "CreateInstances",
                json!({
                    "instanceNames": [row.instance_name],
                    "availabilityZone": row.zone,
                    "blueprintId": row.blueprint_id,
                    "bundleId": row.bundle_id,
                }),
            )
            .await;
        wait_for_instance_state(&emulator, row.instance_name, "running").await;

        let answered = emulator
            .ok_at(
                None,
                Some(row.region),
                "CreateInstanceSnapshot",
                json!({
                    "instanceName": row.instance_name,
                    "instanceSnapshotName": row.snapshot_name,
                }),
            )
            .await;
        let operations = answered["operations"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected an operations array, got {answered:?}"))
            .clone();
        assert_eq!(
            operations.len(),
            2,
            "case {case}: the call acts on the snapshot and on the instance, so expected one \
             entry for each, got {operations:?}"
        );

        // The snapshot's own entry: the snapshot's kind, name and location, and
        // the source instance as its detail.
        let snapshot_entry = &operations[0];
        assert_eq!(
            (
                snapshot_entry["operationType"].as_str(),
                snapshot_entry["resourceType"].as_str(),
                snapshot_entry["resourceName"].as_str(),
                snapshot_entry["operationDetails"].as_str(),
                snapshot_entry["status"].as_str(),
                snapshot_entry["isTerminal"].as_bool(),
            ),
            (
                Some("CreateInstanceSnapshot"),
                Some("InstanceSnapshot"),
                Some(row.snapshot_name),
                Some(row.instance_name),
                Some("Started"),
                Some(false),
            ),
            "case {case}: expected the snapshot's own entry detailing its source, got \
             {snapshot_entry:?}"
        );
        assert_regional(case, "the create's snapshot entry", row.region, snapshot_entry);

        // The instance's entry: the instance's kind, name and ZONE, and the new
        // snapshot as its detail.
        let instance_entry = &operations[1];
        assert_eq!(
            (
                instance_entry["operationType"].as_str(),
                instance_entry["resourceType"].as_str(),
                instance_entry["resourceName"].as_str(),
                instance_entry["operationDetails"].as_str(),
                instance_entry["status"].as_str(),
                instance_entry["isTerminal"].as_bool(),
                instance_entry["location"]["availabilityZone"].as_str(),
                instance_entry["location"]["regionName"].as_str(),
            ),
            (
                Some("CreateInstanceSnapshot"),
                Some("Instance"),
                Some(row.instance_name),
                Some(row.snapshot_name),
                Some("Started"),
                Some(false),
                Some(row.zone),
                Some(row.region),
            ),
            "case {case}: expected the instance's own entry, in its own zone, detailing the \
             snapshot, got {instance_entry:?}"
        );
        for entry in &operations {
            let id = entry["id"].as_str().unwrap_or_default();
            assert!(
                is_uuid_shaped(id),
                "case {case}: expected a uuid-shaped operation id, got {id:?}"
            );
        }
        assert_ne!(
            operations[0]["id"], operations[1]["id"],
            "case {case}: each entry is a record of its own, got {operations:?}"
        );

        // Both readers of the record, and the log read back by the snapshot's
        // name, report the same location.
        assert_regional(
            case,
            "the snapshot read back",
            row.region,
            &snapshot(&emulator, row.region, row.snapshot_name).await,
        );
        assert_regional(
            case,
            "the listed snapshot",
            row.region,
            &listed(&emulator, row.region, row.snapshot_name).await,
        );
        let logged = emulator
            .ok_at(
                None,
                Some(row.region),
                "GetOperationsForResource",
                json!({"resourceName": row.snapshot_name}),
            )
            .await;
        for entry in logged["operations"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected an operations array, got {logged:?}"))
        {
            assert_regional(case, "the logged entry of the snapshot", row.region, entry);
        }

        // The SOURCE is untouched by the rule: the instance still reports the
        // one zone it runs in, and the snapshot names it as its source.
        let instance = emulator
            .ok_at(
                None,
                Some(row.region),
                "GetInstance",
                json!({"instanceName": row.instance_name}),
            )
            .await["instance"]
            .clone();
        assert_eq!(
            instance["location"]["availabilityZone"].as_str(),
            Some(row.zone),
            "case {case}: the source instance is zonal, got {:?}",
            instance["location"]
        );
        let stored = snapshot(&emulator, row.region, row.snapshot_name).await;
        assert_eq!(
            (
                stored["fromInstanceName"].as_str(),
                stored["fromInstanceArn"].as_str(),
            ),
            (
                Some(row.instance_name),
                instance["arn"].as_str(),
            ),
            "case {case}: the snapshot names its source instead of carrying its zone, got \
             {stored:?}"
        );

        // A snapshot made by COPYING one, within the Region the source snapshot
        // is held by, is an instance snapshot too — so it is held by that
        // Region as a whole rather than inheriting a zone.
        wait_for_snapshot_state(&emulator, row.region, row.snapshot_name, "available").await;
        let copied = emulator
            .ok_at(
                None,
                Some(row.region),
                "CopySnapshot",
                json!({
                    "sourceSnapshotName": row.snapshot_name,
                    "targetSnapshotName": row.copy_name,
                    "sourceRegion": row.region,
                }),
            )
            .await;
        assert_regional(
            case,
            "the copy's log entry",
            row.region,
            &copied["operations"][0],
        );
        assert_regional(
            case,
            "the copied snapshot",
            row.region,
            &snapshot(&emulator, row.region, row.copy_name).await,
        );

        // And the entry the DELETE appends reports where the snapshot it removed
        // was held.
        let deleted = emulator
            .ok_at(
                None,
                Some(row.region),
                "DeleteInstanceSnapshot",
                json!({"instanceSnapshotName": row.snapshot_name}),
            )
            .await;
        assert_regional(
            case,
            "the delete's log entry",
            row.region,
            &deleted["operations"][0],
        );
    }
}
