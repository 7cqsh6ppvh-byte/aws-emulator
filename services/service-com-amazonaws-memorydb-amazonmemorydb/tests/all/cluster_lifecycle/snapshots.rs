// SPDX-License-Identifier: CC0-1.0

//! MemoryDB SNAPSHOTS, end to end over the wire: a snapshot is "a copy of an entire
//! cluster at a specific moment in time", so what is asserted here is that the copy is
//! made from the cluster's own persisted state and from the data its own clients wrote,
//! and that every later read answers from that copy.
//!
//! The rules under test, each over a SET of inputs rather than one recorded request:
//!
//! * every member `Snapshot$ClusterConfiguration` reports is the SOURCE cluster's own
//!   value as `DescribeClusters` reports it, for any cluster shape — so the two cannot
//!   disagree, and a shard's captured `Size` follows the data that shard really held;
//! * a snapshot is a POINT-IN-TIME copy: a write to the source after it was taken does
//!   not change what the snapshot reports, and the snapshot outlives the cluster;
//! * a new cluster created from a snapshot starts with the data set the snapshot
//!   captured and nothing written after it;
//! * the listing selects by `SnapshotName`, `ClusterName` and `Source` and pages over
//!   the whole set in name order for any page size the surface's window admits;
//! * the page-size window the listing serves is the SNAPSHOT surface's own: a size inside
//!   it is served and one outside it is refused with the modelled invalid-value error
//!   naming that window's bounds, whatever the cluster-side listings do with the same
//!   size;
//! * naming a resource that is not in state is the modelled not-found fault, re-using a
//!   snapshot name is the modelled already-exists fault, and a source cluster that is
//!   not yet serving is the modelled state fault — each persisting nothing;
//! * a snapshot's tags are its own, reached through its ARN.
//!
//! The harness is the parent suite's ([`super`]): one `MultiServiceRouter` with this
//! service mounted on one shared engine, driven over `awsJson1_1` exactly as a client
//! drives it.

use serde_json::{json, Value};

use super::{
    available_cluster, call, command, error_code, error_message, ok, open_in_vpc, router,
    served_router, slot_ranges, Resp, ACCOUNT, POLL_DEADLINE, POLL_INTERVAL, REGION,
};

/// The HTTP status every modelled fault of this service answers with.
///
/// Both wire protocols this service's model declares are RPC protocols whose request URI
/// names the endpoint and the operation and never a resource, so a fault about the
/// request's CONTENT is a client fault and answers 400 whatever `@httpError` its shape
/// declares — the rule [`crate::fault_http_status`] owns.
const FAULT_STATUS: u16 = 400;

/// The node type every cluster in this suite runs, as the parent suite's helper creates
/// them with.
const NODE_TYPE: &str = "db.t4g.small";

/// The ACL a cluster served WITHOUT in-transit encryption may be governed by — the
/// built-in one MemoryDB provides in every account. The data-plane cases open a
/// plaintext session, so their clusters carry it.
const OPEN_ACCESS: &str = "open-access";

/// The hash slots a cluster spreads over its shards (Redis OSS / Valkey cluster
/// protocol: slots `0..=16383`).
const TOTAL_SLOTS: i64 = 16_384;

/// The page-size window the snapshot listing serves, mirrored from
/// `crate::state::SNAPSHOT_PAGE_SIZE_WINDOW` — the window the SNAPSHOT surface of this
/// service publishes, which is not the cluster-side one. Each bound is exercised AT the
/// bound and one past it.
const PAGE_SIZE_MIN: i64 = 1;
const PAGE_SIZE_MAX: i64 = 50;

/// The page-size window the CLUSTER-side listings serve (`DescribeClusters` and the rest
/// of that surface), mirrored from `crate::state::CLUSTER_PAGE_SIZE_WINDOW`, and the
/// noun those listings name the page size with. Spelled out here rather than taken from
/// the crate under test, so the cases below are independent of the code that enforces
/// the windows; they are what shows the snapshot window is the snapshot SURFACE's own and
/// not the service's.
const CLUSTER_PAGE_SIZE_MIN: i64 = 20;
const CLUSTER_PAGE_SIZE_MAX: i64 = 100;

/// What a listing of either surface answers a page size outside its own window with.
fn window_message(noun: &str, min: i64, max: i64) -> String {
    format!("Invalid value for {noun}. Must be between {min} and {max}")
}

/// The longest name a MemoryDB snapshot may be given, mirrored from
/// `crate::state::MAX_RESOURCE_NAME_LEN`: a name AT this length is accepted, one past it
/// is refused.
const MAX_NAME_LEN: usize = 40;

/// One refused call this suite drives: the case it covers, the operation, the request
/// body, the HTTP status and `__type` it must answer with, and the sentence the service
/// words the refusal in — `None` for a row asserted on its fault alone.
type Refusal = (
    &'static str,
    &'static str,
    Value,
    u16,
    &'static str,
    Option<String>,
);

/// Create a cluster that is serving and reachable in the clear, and answer its endpoint.
async fn served_cluster(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    extra: &[(&str, Value)],
    case: &str,
) -> (String, u16) {
    let mut members: Vec<(&str, Value)> = vec![
        ("ACLName", json!(OPEN_ACCESS)),
        ("TLSEnabled", json!(false)),
    ];
    members.extend(extra.iter().cloned());
    available_cluster(router, name, &members, case).await
}

/// Poll `DescribeSnapshots` for the snapshot `name` until it reports `status`, as a
/// client polls for the transition the clock owes it, and answer the snapshot that
/// reported it.
///
/// The wait is for the CONDITION rather than for a fixed time: the emulator stores the
/// due instant and never sleeps, so whichever poll first observes it ends the wait, on a
/// fast host and a loaded one alike.
///
/// `pub(crate)` so another suite polling a snapshot drives THIS loop rather than a second
/// copy of it.
pub(crate) async fn poll_snapshot_status(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    status: &str,
    case: &str,
) -> Value {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let described = ok(
            router,
            "DescribeSnapshots",
            &json!({ "SnapshotName": name, "ShowDetail": true }),
            case,
        )
        .await;
        let snapshot = described["Snapshots"][0].clone();
        if snapshot["Status"] == json!(status) {
            return snapshot;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the snapshot must reach {status}, got {described}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The `(first, last)` hash-slot pair of each captured shard of `configuration`, in
/// shard order.
///
/// A captured shard carries its range under `ShardDetail$Configuration`, where the source
/// cluster's own shards carry it directly ([`slot_ranges`]), so the two are read apart
/// and compared.
fn captured_slot_ranges(configuration: &Value, case: &str) -> Vec<(i64, i64)> {
    configuration["Shards"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected Shards in {configuration}"))
        .iter()
        .map(|shard| {
            let slots = shard["Configuration"]["Slots"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected Slots in {shard}"));
            let (first, last) = slots
                .split_once('-')
                .unwrap_or_else(|| panic!("case {case:?}: malformed Slots {slots:?}"));
            (
                first
                    .parse()
                    .unwrap_or_else(|_| panic!("case {case:?}: malformed Slots {slots:?}")),
                last.parse()
                    .unwrap_or_else(|_| panic!("case {case:?}: malformed Slots {slots:?}")),
            )
        })
        .collect()
}

/// The `Size` of each captured shard of `configuration`, in whole mebibytes, in shard
/// order — read from the `<n> MB` form `ShardDetail$Size` reports.
fn shard_sizes(configuration: &Value, case: &str) -> Vec<u64> {
    configuration["Shards"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected Shards in {configuration}"))
        .iter()
        .map(|shard| {
            let size = shard["Size"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a Size in {shard}"));
            let (count, unit) = size
                .split_once(' ')
                .unwrap_or_else(|| panic!("case {case:?}: malformed Size {size:?}"));
            assert_eq!(
                unit, "MB",
                "case {case:?}: a captured shard's size must be reported in whole \
                 mebibytes, got {size:?}"
            );
            count
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: malformed Size {size:?}"))
        })
        .collect()
}

/// Write `keys` keys of `payload_bytes` each over a RESP session on the cluster's own
/// data plane, so what a snapshot of it captures is data a client really wrote.
async fn write_keys(
    engine: &engine::InMemoryEngine,
    address: &str,
    port: u16,
    keys: usize,
    payload_bytes: usize,
    case: &str,
) {
    let mut session = open_in_vpc(engine, case, address, port, false).await;
    for index in 0..keys {
        let key = format!("key-{index}");
        let value = "v".repeat(payload_bytes);
        assert_eq!(
            command(case, &mut session, &["SET", &key, &value]).await,
            Resp::Status("OK".to_string()),
            "case {case:?}: a SET on the published endpoint must be accepted"
        );
    }
}

/// One cluster shape a snapshot is taken of.
struct Shape {
    case: &'static str,
    /// The `CreateCluster` members beside the name, node type and ACL.
    extra: &'static [(&'static str, &'static str)],
    /// How many shards the shape asks for, and how many replicas each carries.
    shards: i64,
    replicas: i64,
    /// How many keys of how many bytes a client writes before the snapshot is taken.
    keys: usize,
    payload_bytes: usize,
    /// The `KmsKeyId` the snapshot is asked for with, if any.
    kms_key_id: Option<&'static str>,
}

/// The shapes the first case spans: they differ along the shard layout, the port, the
/// members the cluster carries, how much data the source held when the snapshot was
/// taken, and whether the snapshot was asked for with a KMS key.
const SHAPES: &[Shape] = &[
    Shape {
        case: "a single-shard cluster holding nothing",
        extra: &[],
        shards: 1,
        replicas: 1,
        keys: 0,
        payload_bytes: 0,
        kms_key_id: None,
    },
    Shape {
        case: "a multi-shard cluster holding a megabyte of keys",
        extra: &[
            ("NumShards", "4"),
            ("NumReplicasPerShard", "0"),
            ("Port", "7000"),
            ("SnapshotRetentionLimit", "5"),
        ],
        shards: 4,
        replicas: 0,
        keys: 8,
        payload_bytes: 200_000,
        kms_key_id: Some("alias/aws/memorydb"),
    },
    Shape {
        case: "a replicated cluster holding a handful of small keys",
        extra: &[("NumShards", "2"), ("NumReplicasPerShard", "2")],
        shards: 2,
        replicas: 2,
        keys: 3,
        payload_bytes: 16,
        kms_key_id: None,
    },
];

/// RULE: a snapshot is a copy of the cluster it was taken of — every member of its
/// `ClusterConfiguration` is the source cluster's own value as `DescribeClusters` reports
/// it, its captured shards are the source's layout, and each shard's `Size` follows the
/// data that shard really held — and the copy is of ONE INSTANT: a later write to the
/// source does not change what the snapshot reports.
#[tokio::test]
async fn a_snapshot_copies_the_cluster_it_was_taken_of() {
    let (router, engine) = served_router();
    for (index, shape) in SHAPES.iter().enumerate() {
        let Shape {
            case,
            extra,
            shards,
            replicas,
            keys,
            payload_bytes,
            kms_key_id,
        } = shape;
        let cluster = format!("snapshot-source-{index}");
        let snapshot_name = format!("copy-of-{index}");
        let members: Vec<(&str, Value)> = extra
            .iter()
            .map(|(member, value)| (*member, json!(value.parse::<i64>().unwrap_or_default())))
            .collect();
        let (address, port) = served_cluster(&router, &cluster, &members, case).await;
        write_keys(&engine, &address, port, *keys, *payload_bytes, case).await;

        let mut request = json!({ "ClusterName": &cluster, "SnapshotName": &snapshot_name });
        if let Some(kms_key_id) = kms_key_id {
            request["KmsKeyId"] = json!(kms_key_id);
        }
        let created = ok(&router, "CreateSnapshot", &request, case).await;
        let snapshot = created["Snapshot"].clone();

        assert_eq!(
            snapshot["Name"],
            json!(&snapshot_name),
            "case {case:?}: the snapshot must report the name it was given, got {created}"
        );
        assert_eq!(
            snapshot["Status"],
            json!("creating"),
            "case {case:?}: a snapshot AWS has only just accepted is still being taken, \
             got {created}"
        );
        assert_eq!(
            snapshot["Source"],
            json!("manual"),
            "case {case:?}: a snapshot a caller asked for is a manual one, got {created}"
        );
        assert_eq!(
            snapshot["ARN"],
            json!(format!(
                "arn:aws:memorydb:{REGION}:{ACCOUNT}:snapshot/{snapshot_name}"
            )),
            "case {case:?}: the snapshot's ARN must name it in the region the request was \
             signed for, got {created}"
        );
        assert_eq!(
            snapshot["KmsKeyId"].as_str(),
            *kms_key_id,
            "case {case:?}: the snapshot must report the KMS key it was asked for and no \
             other, got {created}"
        );

        // The configuration the snapshot captured IS the source cluster's, member for
        // member, as that cluster's own describe reports it.
        let described = ok(
            &router,
            "DescribeClusters",
            &json!({ "ClusterName": &cluster, "ShowShardDetails": true }),
            case,
        )
        .await;
        let source = described["Clusters"][0].clone();
        let configuration = snapshot["ClusterConfiguration"].clone();
        for member in [
            "Name",
            "Description",
            "NodeType",
            "Engine",
            "EngineVersion",
            "MaintenanceWindow",
            "SnapshotWindow",
            "SnapshotRetentionLimit",
            "ParameterGroupName",
            "SubnetGroupName",
        ] {
            assert_eq!(
                configuration[member], source[member],
                "case {case:?}: the captured {member} must be the source cluster's, got \
                 {configuration} against {source}"
            );
        }
        assert_eq!(
            configuration["NumShards"], source["NumberOfShards"],
            "case {case:?}: the captured shard count must be the source cluster's, got \
             {configuration}"
        );
        assert_eq!(
            configuration["Port"],
            source["ClusterEndpoint"]["Port"],
            "case {case:?}: the captured port must be the one the source cluster serves \
             on, got {configuration}"
        );
        assert_eq!(
            configuration["TopicArn"], source["SnsTopicArn"],
            "case {case:?}: the captured topic must be the source cluster's, got \
             {configuration}"
        );

        // The captured shards are the source's layout: as many as the cluster has, each
        // carrying its slots and the cluster's replica count.
        let captured_shards = configuration["Shards"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected Shards in {configuration}"))
            .clone();
        assert_eq!(
            i64::try_from(captured_shards.len()).unwrap_or_default(),
            *shards,
            "case {case:?}: the snapshot must capture every shard of the cluster, got \
             {configuration}"
        );
        for shard in &captured_shards {
            assert_eq!(
                shard["Configuration"]["ReplicaCount"],
                json!(replicas),
                "case {case:?}: a captured shard must report the replica count the cluster \
                 ran, got {shard}"
            );
            assert!(
                shard["SnapshotCreationTime"].is_number(),
                "case {case:?}: a captured shard must report when it was taken, got {shard}"
            );
        }
        // The captured slot ranges are the cluster's own: contiguous, covering every
        // hash slot exactly once.
        let ranges = captured_slot_ranges(&configuration, case);
        assert_eq!(
            ranges,
            slot_ranges(&source, case),
            "case {case:?}: the captured slots must be the source cluster's, got \
             {configuration}"
        );
        assert_eq!(
            (ranges.first().map(|(first, _)| *first), ranges.last().map(|(_, last)| *last)),
            (Some(0), Some(TOTAL_SLOTS - 1)),
            "case {case:?}: the captured shards must cover the whole keyspace, got {ranges:?}"
        );

        // The size each shard reports follows the DATA it held: a shard of a cluster
        // nothing was written to reports nothing, and the shards of one that was written
        // to report what their own keys took.
        let sizes = shard_sizes(&configuration, case);
        let captured: u64 = sizes.iter().sum();
        if *keys == 0 {
            assert_eq!(
                captured, 0,
                "case {case:?}: a snapshot of a cluster holding nothing captures nothing, \
                 got {sizes:?}"
            );
        } else {
            assert!(
                captured > 0,
                "case {case:?}: a snapshot of a cluster holding {keys} keys must report \
                 the data it captured, got {sizes:?}"
            );
        }

        // The snapshot settles to its terminal status without any caller doing anything,
        // and what it reports then is what the create reported.
        let settled = poll_snapshot_status(&router, &snapshot_name, "available", case).await;
        assert_eq!(
            settled["ClusterConfiguration"], configuration,
            "case {case:?}: a settled snapshot reports the configuration it captured, got \
             {settled}"
        );

        // A write to the SOURCE after the snapshot was taken does not reach the copy.
        write_keys(&engine, &address, port, 4, 300_000, case).await;
        let reread = ok(
            &router,
            "DescribeSnapshots",
            &json!({ "SnapshotName": &snapshot_name, "ShowDetail": true }),
            case,
        )
        .await;
        assert_eq!(
            shard_sizes(&reread["Snapshots"][0]["ClusterConfiguration"], case),
            sizes,
            "case {case:?}: a snapshot is a copy of one instant, so a later write to the \
             source cannot change it, got {reread}"
        );

        // `ShowDetail` is what decides whether the shard configuration is described at
        // all; the rest of the configuration is reported either way.
        let without_detail = ok(
            &router,
            "DescribeSnapshots",
            &json!({ "SnapshotName": &snapshot_name }),
            case,
        )
        .await;
        let brief = without_detail["Snapshots"][0]["ClusterConfiguration"].clone();
        assert!(
            brief["Shards"].is_null(),
            "case {case:?}: a listing that did not ask for detail describes no shards, got \
             {without_detail}"
        );
        assert_eq!(
            brief["NumShards"], configuration["NumShards"],
            "case {case:?}: the rest of the configuration is reported either way, got \
             {without_detail}"
        );
    }
}

/// RULE: a snapshot outlives the cluster it was taken of, and a cluster created from one
/// starts with the data set that snapshot captured and nothing written after it.
#[tokio::test]
async fn a_cluster_created_from_a_snapshot_starts_with_what_the_snapshot_captured() {
    let (router, engine) = served_router();
    let case = "restore from a snapshot";
    let (address, port) = served_cluster(&router, "restore-source", &[], case).await;

    // Written BEFORE the snapshot, so it is part of the copy.
    let mut session = open_in_vpc(&engine, case, &address, port, false).await;
    assert_eq!(
        command(case, &mut session, &["SET", "before", "captured"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: a SET on the source must be accepted"
    );
    ok(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "restore-source", "SnapshotName": "restore-point" }),
        case,
    )
    .await;
    // ... and AFTER it, so it is not.
    assert_eq!(
        command(case, &mut session, &["SET", "after", "not-captured"]).await,
        Resp::Status("OK".to_string()),
        "case {case:?}: a later SET on the source must be accepted"
    );
    poll_snapshot_status(&router, "restore-point", "available", case).await;

    let restored = ok(
        &router,
        "CreateCluster",
        &json!({
            "ClusterName": "restored",
            "NodeType": NODE_TYPE,
            "ACLName": OPEN_ACCESS,
            "TLSEnabled": false,
            "SnapshotName": "restore-point",
        }),
        case,
    )
    .await;
    let endpoint = restored["Cluster"]["ClusterEndpoint"].clone();
    let restored_address = endpoint["Address"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an address in {restored}"))
        .to_string();
    let restored_port = u16::try_from(endpoint["Port"].as_u64().unwrap_or_default())
        .unwrap_or_else(|_| panic!("case {case:?}: expected a port in {restored}"));

    // The SOURCE snapshot is observably in the restore: either the transient status the
    // clock still owes it or the settled one it is carried back to.
    let during = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "SnapshotName": "restore-point" }),
        case,
    )
    .await;
    let status = during["Snapshots"][0]["Status"].as_str().unwrap_or_default();
    assert!(
        ["restoring", "available"].contains(&status),
        "case {case:?}: a snapshot being restored from reports restoring until the clock \
         carries it back to available, got {during}"
    );
    poll_snapshot_status(&router, "restore-point", "available", case).await;

    let mut session = open_in_vpc(&engine, case, &restored_address, restored_port, false).await;
    assert_eq!(
        command(case, &mut session, &["GET", "before"]).await,
        Resp::Bulk("captured".to_string()),
        "case {case:?}: the restored cluster must hold what the snapshot captured"
    );
    assert_eq!(
        command(case, &mut session, &["GET", "after"]).await,
        Resp::Nil,
        "case {case:?}: a key written to the source after the snapshot was taken is not \
         part of it"
    );

    // The snapshot outlives its source: deleting the cluster takes neither the snapshot
    // nor what it captured away.
    ok(
        &router,
        "DeleteCluster",
        &json!({ "ClusterName": "restore-source" }),
        case,
    )
    .await;
    let surviving = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "ClusterName": "restore-source", "ShowDetail": true }),
        case,
    )
    .await;
    assert_eq!(
        surviving["Snapshots"][0]["Name"],
        json!("restore-point"),
        "case {case:?}: a snapshot is a resource of its own, so it survives its source, \
         got {surviving}"
    );
}

/// RULE: the snapshot listing answers from state — selected by the `SnapshotName`,
/// `ClusterName` and `Source` the request names — and pages over the whole selection in
/// name order for any page size this surface's window admits.
#[tokio::test]
async fn the_snapshot_listing_selects_and_pages_over_state() {
    let router = router();
    let case = "snapshot listing";
    ok(
        &router,
        "CreateCluster",
        &json!({ "ClusterName": "listed", "NodeType": NODE_TYPE, "ACLName": OPEN_ACCESS }),
        case,
    )
    .await;
    ok(
        &router,
        "CreateCluster",
        &json!({ "ClusterName": "other", "NodeType": NODE_TYPE, "ACLName": OPEN_ACCESS }),
        case,
    )
    .await;
    super::poll_cluster_status(&router, "listed", "available", case).await;
    super::poll_cluster_status(&router, "other", "available", case).await;

    // One more snapshot than the smallest page the window admits, so a page size at that
    // bound really is followed by a second page.
    let count = usize::try_from(PAGE_SIZE_MIN).unwrap_or_default() + 1;
    let mut expected: Vec<String> = Vec::with_capacity(count);
    for index in 0..count {
        let name = format!("listed-snapshot-{index:03}");
        ok(
            &router,
            "CreateSnapshot",
            &json!({ "ClusterName": "listed", "SnapshotName": &name }),
            case,
        )
        .await;
        expected.push(name);
    }
    ok(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "other", "SnapshotName": "other-snapshot" }),
        case,
    )
    .await;
    expected.sort();

    // Every page size the window admits, AT each bound, pages over the whole selection
    // in name order; a size outside it names no page.
    for page_size in [PAGE_SIZE_MIN, PAGE_SIZE_MAX] {
        let case = format!("{case} with MaxResults {page_size}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = json!({ "ClusterName": "listed", "MaxResults": page_size });
            if let Some(token) = token.as_deref() {
                request["NextToken"] = json!(token);
            }
            let page = ok(&router, "DescribeSnapshots", &request, &case).await;
            let items = page["Snapshots"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected Snapshots in {page}"));
            assert!(
                i64::try_from(items.len()).unwrap_or_default() <= page_size,
                "case {case:?}: a page must not be longer than the size asked for, got {page}"
            );
            seen.extend(
                items
                    .iter()
                    .map(|snapshot| snapshot["Name"].as_str().unwrap_or_default().to_string()),
            );
            token = page["NextToken"].as_str().map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, expected,
            "case {case:?}: the pages together must be the whole selection, in name order"
        );
    }

    // The selections: by source cluster, by one name, and by provenance.
    let only_other = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "ClusterName": "other" }),
        case,
    )
    .await;
    let names: Vec<&str> = only_other["Snapshots"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected Snapshots in {only_other}"))
        .iter()
        .map(|snapshot| snapshot["Name"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        names,
        vec!["other-snapshot"],
        "case {case:?}: a listing of one cluster's snapshots reports only that cluster's"
    );
    let by_name = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "SnapshotName": "LISTED-SNAPSHOT-000" }),
        case,
    )
    .await;
    assert_eq!(
        by_name["Snapshots"][0]["Name"],
        json!("listed-snapshot-000"),
        "case {case:?}: a snapshot name is a case-insensitive identifier, got {by_name}"
    );
    let manual = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "Source": "user", "MaxResults": PAGE_SIZE_MAX }),
        case,
    )
    .await;
    assert_eq!(
        manual["Snapshots"].as_array().map(Vec::len),
        Some(count + 1),
        "case {case:?}: every snapshot a caller asked for is a manual one, got {manual}"
    );
    let automated = ok(&router, "DescribeSnapshots", &json!({ "Source": "system" }), case).await;
    assert_eq!(
        automated["Snapshots"],
        json!([]),
        "case {case:?}: nothing here took an automatic backup, got {automated}"
    );
    // A selection that names a cluster this store holds no snapshot of is an empty page,
    // not a fault: `DescribeSnapshots` models no cluster not-found error.
    let empty = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "ClusterName": "no-such-cluster" }),
        case,
    )
    .await;
    assert_eq!(
        empty["Snapshots"],
        json!([]),
        "case {case:?}: a cluster with no snapshots selects none, got {empty}"
    );
}

/// RULE: every snapshot call resolves what the request names against state before it
/// acts — an absent cluster or snapshot is that resource's modelled not-found fault, a
/// name already taken is the already-exists fault, a source cluster that is not serving
/// yet is the state fault, and a value the service cannot serve is the invalid-value
/// fault — and a refused call persists nothing.
#[tokio::test]
async fn snapshot_calls_are_refused_from_state() {
    let router = router();
    let case = "snapshot refusals";
    ok(
        &router,
        "CreateCluster",
        &json!({ "ClusterName": "refusals", "NodeType": NODE_TYPE, "ACLName": OPEN_ACCESS }),
        case,
    )
    .await;

    // A cluster AWS has only just accepted is not serving yet, so there is nothing to
    // copy: the modelled state fault, whose sentence states the status the call admits.
    let (status, body) = call(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "refusals", "SnapshotName": "too-early" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "InvalidClusterStateFault"),
        "case {case:?}: a cluster that is still being created cannot be copied, got \
         {status} with {body}"
    );
    assert_eq!(
        error_message(&body, case),
        "Cluster must be in available state in order to create a snapshot.",
        "case {case:?}: the refusal states the status this call admits, got {body}"
    );
    super::poll_cluster_status(&router, "refusals", "available", case).await;

    // A name AT the length bound is accepted; one past it is refused.
    let longest = format!("s{}", "n".repeat(MAX_NAME_LEN - 1));
    ok(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "refusals", "SnapshotName": &longest }),
        case,
    )
    .await;
    ok(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "refusals", "SnapshotName": "taken" }),
        case,
    )
    .await;

    // (case, operation, request, status, code, the sentence when the service words one)
    let rows: Vec<Refusal> = vec![
        (
            "a cluster that is not in state",
            "CreateSnapshot",
            json!({ "ClusterName": "no-such-cluster", "SnapshotName": "orphan" }),
            FAULT_STATUS,
            "ClusterNotFoundFault",
            Some("Cluster not found: no-such-cluster".to_string()),
        ),
        (
            "a snapshot name already taken",
            "CreateSnapshot",
            json!({ "ClusterName": "refusals", "SnapshotName": "taken" }),
            FAULT_STATUS,
            "SnapshotAlreadyExistsFault",
            Some("Snapshot taken already exists.".to_string()),
        ),
        (
            "the same name in another letter case",
            "CreateSnapshot",
            json!({ "ClusterName": "refusals", "SnapshotName": "TAKEN" }),
            400,
            "SnapshotAlreadyExistsFault",
            Some("Snapshot taken already exists.".to_string()),
        ),
        (
            "a name one character past the bound",
            "CreateSnapshot",
            json!({
                "ClusterName": "refusals",
                "SnapshotName": format!("s{}", "n".repeat(MAX_NAME_LEN)),
            }),
            400,
            "InvalidParameterValueException",
            Some(format!(
                "Snapshot name length must be less than {MAX_NAME_LEN}."
            )),
        ),
        (
            "a name that does not begin with a letter",
            "CreateSnapshot",
            json!({ "ClusterName": "refusals", "SnapshotName": "1-leading-digit" }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a name ending in a hyphen",
            "CreateSnapshot",
            json!({ "ClusterName": "refusals", "SnapshotName": "trailing-" }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a name with two consecutive hyphens",
            "CreateSnapshot",
            json!({ "ClusterName": "refusals", "SnapshotName": "double--hyphen" }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a tag key carrying the prefix AWS reserves",
            "CreateSnapshot",
            json!({
                "ClusterName": "refusals",
                "SnapshotName": "reserved-tag",
                "Tags": [{ "Key": "aws:owner", "Value": "me" }],
            }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a snapshot that is not in state",
            "DescribeSnapshots",
            json!({ "SnapshotName": "no-such-snapshot" }),
            FAULT_STATUS,
            "SnapshotNotFoundFault",
            Some("Snapshot with name no-such-snapshot not found".to_string()),
        ),
        (
            "a source selection the member does not offer",
            "DescribeSnapshots",
            json!({ "Source": "nope" }),
            400,
            "InvalidParameterValueException",
            Some(
                "Invalid snapshot source specified. If specified, should be either \
                 'automated' or 'manual'"
                    .to_string(),
            ),
        ),
        (
            "a source selection in another letter case",
            "DescribeSnapshots",
            json!({ "Source": "User" }),
            400,
            "InvalidParameterValueException",
            Some(
                "Invalid snapshot source specified. If specified, should be either \
                 'automated' or 'manual'"
                    .to_string(),
            ),
        ),
        (
            "a page size one below the window",
            "DescribeSnapshots",
            json!({ "MaxResults": PAGE_SIZE_MIN - 1 }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a page size one above the window",
            "DescribeSnapshots",
            json!({ "MaxResults": PAGE_SIZE_MAX + 1 }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a page token no page was minted for",
            "DescribeSnapshots",
            json!({ "NextToken": "zzz-no-such-position" }),
            400,
            "InvalidParameterValueException",
            None,
        ),
        (
            "a restore from a snapshot that is not in state",
            "CreateCluster",
            json!({
                "ClusterName": "from-nothing",
                "NodeType": NODE_TYPE,
                "ACLName": OPEN_ACCESS,
                "SnapshotName": "no-such-snapshot",
            }),
            400,
            "InvalidParameterValueException",
            Some("A snapshot named no-such-snapshot does not exist.".to_string()),
        ),
    ];
    for (label, operation, request, want_status, want_code, want_message) in rows {
        let case = format!("{case}: {label}");
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (want_status, want_code),
            "case {case:?}: expected the modelled refusal, got {status} with {body}"
        );
        if let Some(want_message) = want_message {
            assert_eq!(
                error_message(&body, &case),
                want_message,
                "case {case:?}: the refusal must be worded as the service words it, got \
                 {body}"
            );
        }
    }

    // Nothing a refused call named was persisted: the store holds exactly the two
    // snapshots the two accepted calls took.
    let listed = ok(
        &router,
        "DescribeSnapshots",
        &json!({ "MaxResults": PAGE_SIZE_MAX }),
        case,
    )
    .await;
    let mut names: Vec<&str> = listed["Snapshots"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected Snapshots in {listed}"))
        .iter()
        .map(|snapshot| snapshot["Name"].as_str().unwrap_or_default())
        .collect();
    names.sort_unstable();
    let mut expected = vec![longest.as_str(), "taken"];
    expected.sort_unstable();
    assert_eq!(
        names, expected,
        "case {case:?}: a refused call persists nothing, got {listed}"
    );
}

/// RULE: deleting a snapshot takes it out of state — a later read of it is the modelled
/// not-found fault, its tags go with it and its name is free again — and a snapshot that
/// is not in its settled status is refused instead, persisting nothing.
#[tokio::test]
async fn a_deleted_snapshot_is_gone_from_state() {
    let router = router();
    let case = "snapshot deletion";
    ok(
        &router,
        "CreateCluster",
        &json!({ "ClusterName": "deleted-source", "NodeType": NODE_TYPE, "ACLName": OPEN_ACCESS }),
        case,
    )
    .await;
    super::poll_cluster_status(&router, "deleted-source", "available", case).await;

    // A snapshot AWS is still taking has work in flight over it, so a delete of it is
    // refused. Which of the two this call meets is up to the clock — the snapshot is owed
    // `available` a fixed span after it was taken — so both answers are admitted here,
    // and each is asserted whole: a refusal names the status it refused and leaves the
    // snapshot in state, an acceptance reports the snapshot it removed.
    ok(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "deleted-source", "SnapshotName": "still-creating" }),
        case,
    )
    .await;
    let (status, body) = call(
        &router,
        "DeleteSnapshot",
        &json!({ "SnapshotName": "still-creating" }),
    )
    .await;
    if status == FAULT_STATUS {
        assert_eq!(
            error_code(&body).as_str(),
            "InvalidSnapshotStateFault",
            "case {case:?}: a snapshot that is still being taken cannot be deleted, got \
             {body}"
        );
        assert_eq!(
            error_message(&body, case),
            "Snapshot still-creating is in creating state, not available.",
            "case {case:?}: the refusal names the status it refused, got {body}"
        );
        let still_there = poll_snapshot_status(&router, "still-creating", "available", case).await;
        assert_eq!(
            still_there["Name"],
            json!("still-creating"),
            "case {case:?}: a refused delete removes nothing, got {still_there}"
        );
    } else {
        assert_eq!(
            (status, body["Snapshot"]["Status"].as_str()),
            (200, Some("deleting")),
            "case {case:?}: a delete of a settled snapshot reports the snapshot it \
             removed, got {status} with {body}"
        );
    }

    // The settled lifecycle: taken, read back, deleted, gone.
    ok(
        &router,
        "CreateSnapshot",
        &json!({
            "ClusterName": "deleted-source",
            "SnapshotName": "short-lived",
            "Tags": [{ "Key": "team", "Value": "data" }],
        }),
        case,
    )
    .await;
    let settled = poll_snapshot_status(&router, "short-lived", "available", case).await;
    let arn = settled["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an ARN in {settled}"))
        .to_string();
    let deleted = ok(
        &router,
        "DeleteSnapshot",
        &json!({ "SnapshotName": "SHORT-LIVED" }),
        case,
    )
    .await;
    assert_eq!(
        deleted["Snapshot"]["Status"],
        json!("deleting"),
        "case {case:?}: MemoryDB begins deleting the snapshot at once, got {deleted}"
    );
    assert_eq!(
        deleted["Snapshot"]["ClusterConfiguration"], settled["ClusterConfiguration"],
        "case {case:?}: the delete reports the snapshot as the caller last had it, got \
         {deleted}"
    );

    // (case, operation, request, code) — every read of a snapshot that is gone, and a
    // name no snapshot ever carried, answer the same not-found fault.
    let rows: [(&str, &str, Value, &str); 3] = [
        (
            "a read of the snapshot that was deleted",
            "DescribeSnapshots",
            json!({ "SnapshotName": "short-lived" }),
            "SnapshotNotFoundFault",
        ),
        (
            "its tags, which went with it",
            "ListTags",
            json!({ "ResourceArn": &arn }),
            "SnapshotNotFoundFault",
        ),
        (
            "a second delete of it",
            "DeleteSnapshot",
            json!({ "SnapshotName": "short-lived" }),
            "SnapshotNotFoundFault",
        ),
    ];
    for (label, operation, request, want_code) in rows {
        let case = format!("{case}: {label}");
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (FAULT_STATUS, want_code),
            "case {case:?}: expected the modelled refusal, got {status} with {body}"
        );
    }
    // The name a deleted snapshot held is free again, and the snapshot taken under it is
    // a new resource with none of the old one's tags.
    let retaken = ok(
        &router,
        "CreateSnapshot",
        &json!({ "ClusterName": "deleted-source", "SnapshotName": "short-lived" }),
        case,
    )
    .await;
    assert_eq!(
        retaken["Snapshot"]["ARN"],
        json!(&arn),
        "case {case:?}: the name is free again, got {retaken}"
    );
    let tags = ok(&router, "ListTags", &json!({ "ResourceArn": &arn }), case).await;
    assert_eq!(
        tags["TagList"],
        json!([]),
        "case {case:?}: a snapshot re-taken under a name that once carried tags starts \
         with none, got {tags}"
    );
}

/// RULE: a snapshot's tags are its own, reached through the ARN its create minted — the
/// same tag surface every other MemoryDB resource has — and an ARN naming a snapshot
/// this store does not hold is the modelled snapshot not-found fault.
#[tokio::test]
async fn a_snapshots_tags_are_reached_through_its_arn() {
    let router = router();
    let case = "snapshot tags";
    ok(
        &router,
        "CreateCluster",
        &json!({ "ClusterName": "tagged-source", "NodeType": NODE_TYPE, "ACLName": OPEN_ACCESS }),
        case,
    )
    .await;
    super::poll_cluster_status(&router, "tagged-source", "available", case).await;
    let created = ok(
        &router,
        "CreateSnapshot",
        &json!({
            "ClusterName": "tagged-source",
            "SnapshotName": "tagged-snapshot",
            "Tags": [{ "Key": "team", "Value": "data" }, { "Key": "tier", "Value": "gold" }],
        }),
        case,
    )
    .await;
    let arn = created["Snapshot"]["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an ARN in {created}"))
        .to_string();

    let listed = ok(&router, "ListTags", &json!({ "ResourceArn": &arn }), case).await;
    assert_eq!(
        listed["TagList"],
        json!([
            { "Key": "team", "Value": "data" },
            { "Key": "tier", "Value": "gold" },
        ]),
        "case {case:?}: the snapshot carries exactly the tags its create was given, got \
         {listed}"
    );
    let tagged = ok(
        &router,
        "TagResource",
        &json!({ "ResourceArn": &arn, "Tags": [{ "Key": "tier", "Value": "silver" }] }),
        case,
    )
    .await;
    assert_eq!(
        tagged["TagList"],
        json!([
            { "Key": "team", "Value": "data" },
            { "Key": "tier", "Value": "silver" },
        ]),
        "case {case:?}: a tag mutation on a snapshot replaces the key it names, got {tagged}"
    );
    let untagged = ok(
        &router,
        "UntagResource",
        &json!({ "ResourceArn": &arn, "TagKeys": ["team"] }),
        case,
    )
    .await;
    assert_eq!(
        untagged["TagList"],
        json!([{ "Key": "tier", "Value": "silver" }]),
        "case {case:?}: removing a tag leaves the rest, got {untagged}"
    );

    // An ARN of the right shape naming a snapshot this store does not hold resolves to
    // nothing, which is that kind's own not-found fault.
    let absent = format!("arn:aws:memorydb:{REGION}:{ACCOUNT}:snapshot/no-such-snapshot");
    let (status, body) = call(&router, "ListTags", &json!({ "ResourceArn": absent })).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (FAULT_STATUS, "SnapshotNotFoundFault"),
        "case {case:?}: an ARN naming no snapshot is the snapshot not-found fault, got \
         {status} with {body}"
    );
}

/// RULE: the page-size window a listing bounds `MaxResults` by is the one ITS OWN
/// resource surface publishes — the snapshot listing serves `1..=50` and refuses anything
/// outside it with the modelled `InvalidParameterValueException` naming those bounds,
/// while the cluster-side listings serve `20..=100` under their own noun. So one page
/// size can be served by one surface and refused by the other, and neither window stands
/// in for the whole service.
#[tokio::test]
async fn the_page_size_window_the_snapshot_listing_serves_is_its_own_surfaces() {
    let router = router();
    let case = "snapshot page-size window";
    ok(
        &router,
        "CreateCluster",
        &json!({ "ClusterName": "windowed", "NodeType": NODE_TYPE, "ACLName": OPEN_ACCESS }),
        case,
    )
    .await;
    super::poll_cluster_status(&router, "windowed", "available", case).await;
    // More than one snapshot, so a page size the window admits can stop short of the set
    // and a served size is seen to bound the page rather than merely be tolerated.
    let mut expected: Vec<String> = Vec::new();
    for index in 0..3 {
        let name = format!("windowed-snapshot-{index:03}");
        ok(
            &router,
            "CreateSnapshot",
            &json!({ "ClusterName": "windowed", "SnapshotName": &name }),
            case,
        )
        .await;
        expected.push(name);
    }
    expected.sort();
    let total = expected.len();

    // (page size, served by the snapshot listing?, served by the cluster-side listings?).
    // The rows span both windows: each bound of each, one inside and one past each bound,
    // the sizes only one surface serves, and sizes neither serves.
    let rows: &[(i64, bool, bool)] = &[
        (PAGE_SIZE_MIN, true, false),
        (PAGE_SIZE_MIN + 1, true, false),
        (CLUSTER_PAGE_SIZE_MIN - 1, true, false),
        (CLUSTER_PAGE_SIZE_MIN, true, true),
        (PAGE_SIZE_MAX - 1, true, true),
        (PAGE_SIZE_MAX, true, true),
        (PAGE_SIZE_MAX + 1, false, true),
        (CLUSTER_PAGE_SIZE_MAX, false, true),
        (CLUSTER_PAGE_SIZE_MAX + 1, false, false),
        (0, false, false),
        (-1, false, false),
        (i64::from(i16::MAX), false, false),
    ];
    let snapshot_refusal = window_message("max results", PAGE_SIZE_MIN, PAGE_SIZE_MAX);
    let cluster_refusal = window_message(
        "max records",
        CLUSTER_PAGE_SIZE_MIN,
        CLUSTER_PAGE_SIZE_MAX,
    );

    for (page_size, snapshots_serve, clusters_serve) in rows.iter().copied() {
        let case = format!("{case}: DescribeSnapshots MaxResults={page_size}");
        let (status, body) = call(&router, "DescribeSnapshots", &json!({ "MaxResults": page_size })).await;
        if snapshots_serve {
            assert_eq!(
                status, 200,
                "case {case:?}: the snapshot window serves this size, got {status} with \
                 {body}"
            );
            let items = body["Snapshots"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: expected Snapshots in {body}"));
            let wanted = total.min(usize::try_from(page_size).unwrap_or(usize::MAX));
            assert_eq!(
                items.len(),
                wanted,
                "case {case:?}: a page of a set of {total} holds {wanted} snapshots, got \
                 {body}"
            );
            assert_eq!(
                body["NextToken"].is_string(),
                items.len() < total,
                "case {case:?}: a token is handed out exactly when the page stopped short \
                 of the set, got {body}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidParameterValueException"),
                "case {case:?}: expected the modelled invalid-value refusal, got {status} \
                 with {body}"
            );
            assert_eq!(
                error_message(&body, &case),
                snapshot_refusal,
                "case {case:?}: the refusal must name the snapshot window's own bounds, \
                 got {body}"
            );
        }

        // The SAME page size against a listing of the cluster-side surface: its own
        // window decides, so the two surfaces disagree about the sizes between them.
        let case = format!("{case}, DescribeClusters with it");
        let (status, body) = call(&router, "DescribeClusters", &json!({ "MaxResults": page_size })).await;
        if clusters_serve {
            assert_eq!(
                status, 200,
                "case {case:?}: the cluster-side window serves this size, got {status} \
                 with {body}"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidParameterValueException"),
                "case {case:?}: expected the modelled invalid-value refusal, got {status} \
                 with {body}"
            );
            assert_eq!(
                error_message(&body, &case),
                cluster_refusal,
                "case {case:?}: the refusal must name the cluster-side window's own \
                 bounds, got {body}"
            );
        }
    }

    // The smallest size the snapshot window serves really pages: a walk at that size
    // hands out one snapshot plus a token per call and visits the whole set once, in the
    // listing's own order — the paging loop a client cannot run at all if the size is
    // refused.
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0_usize;
    loop {
        let mut request = json!({ "MaxResults": PAGE_SIZE_MIN });
        if let Some(token) = token.as_deref() {
            request["NextToken"] = json!(token);
        }
        let body = ok(&router, "DescribeSnapshots", &request, case).await;
        let items = body["Snapshots"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected Snapshots in {body}"))
            .clone();
        token = body["NextToken"].as_str().map(str::to_string);
        if token.is_some() {
            assert_eq!(
                i64::try_from(items.len()).unwrap_or_default(),
                PAGE_SIZE_MIN,
                "case {case:?}: a page before the last holds exactly {PAGE_SIZE_MIN} \
                 snapshots, got {body}"
            );
        }
        walked.extend(
            items
                .iter()
                .map(|snapshot| snapshot["Name"].as_str().unwrap_or_default().to_string()),
        );
        pages += 1;
        assert!(
            pages <= total,
            "case {case:?}: the walk must end, got {pages} pages"
        );
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        (pages, &walked),
        (total, &expected),
        "case {case:?}: a set of {total} takes {total} pages of {PAGE_SIZE_MIN} and the \
         pages together are the whole listing, in name order"
    );
}
