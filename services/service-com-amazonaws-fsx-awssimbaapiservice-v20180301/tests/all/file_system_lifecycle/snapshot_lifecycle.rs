// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FSx snapshot slice, driven over the wire.
//!
//! RULE: a snapshot is a resource of its own, taken OF a volume this account holds — so an
//! accepted `CreateSnapshot` persists a record in `CREATING` and answers with it, the clock
//! then owes it `AVAILABLE`, `DescribeSnapshots` reports exactly those stored values
//! (selected by the ids a request names, which override its filters, and paged at
//! `MaxResults` under a cursor scoped to that selection), the tagging operations work on the
//! snapshot's own ARN like they do on every other FSx resource, and `DeleteSnapshot` moves
//! the record to `DELETING` and lets the clock remove it. A `VolumeId` the account holds no
//! volume for, a configuration of a type the volume is not, and a create past this store's
//! own bound are each refused with the error the model declares for that class and store
//! nothing; and a snapshot never outlives the volume it is a point in time of.
//!
//! Every case goes through the same front door a client uses, through the helpers in the
//! parent suite: nothing here reaches into the store directly, so a response that is not
//! computed from persisted state cannot pass. The tables span what the rule generalises over
//! — which volume a snapshot is of, whether that volume copies its tags, how a listing
//! selects (by id, by each modelled filter name, by both), where a page boundary falls, and
//! which class of request is refused — rather than one recorded request.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_fsx_awssimbaapiservice_v20180301::state::MAX_SNAPSHOTS_PER_VOLUME;
use smithy_server_runtime::MultiServiceRouter;

use crate::file_system_lifecycle::{
    emulator, ok, tag_pairs, with_client_request_token, Emulator, ACCOUNT, REGION,
};
use crate::not_found_messages::error_of;

/// How long a wait below gives a clock-owed transition to be materialised: far longer than
/// the service's own transition span, so what a wait is bounded by is the CONDITION and not
/// how fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
/// How long a wait below pauses between two looks.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// The modelled `SnapshotLifecycle` values this suite observes
/// (`smithy_query(query="shape", shape="SnapshotLifecycle")`: PENDING | CREATING | DELETING |
/// AVAILABLE | FAILED).
const CREATING: &str = "CREATING";
/// See [`CREATING`].
const AVAILABLE: &str = "AVAILABLE";
/// See [`CREATING`].
const DELETING: &str = "DELETING";

/// The modelled `SnapshotType` of a snapshot of an OpenZFS volume
/// (`smithy_query(query="shape", shape="SnapshotType")`: ONTAP | OPENZFS).
const OPENZFS: &str = "OPENZFS";

/// The modelled `SnapshotFilterName`s `DescribeSnapshots` selects by
/// (`smithy_query(query="shape", shape="SnapshotFilterName")`).
const FILTER_FILE_SYSTEM_ID: &str = "file-system-id";
/// See [`FILTER_FILE_SYSTEM_ID`].
const FILTER_VOLUME_ID: &str = "volume-id";

/// The most snapshots this store holds of one volume: the service's own bound, read from
/// the crate so a case cannot drift from it.
const CROWDED: usize = MAX_SNAPSHOTS_PER_VOLUME;

/// A `VolumeId` of the shape the model fixes (`^(fsvol-[0-9a-f]{17,})$`, `length 23..23`)
/// that names no volume of this account.
const UNHELD_VOLUME: &str = "fsvol-0ffffffffffffffff";

/// A `SnapshotId` of the shape the model fixes (`^((fs)?volsnap-[0-9a-f]{8,})$`) that names
/// no snapshot of this account.
const UNHELD_SNAPSHOT: &str = "fsvolsnap-0ffffffffffffffff";

/// The whole `SnapshotNotFound$Message` `DescribeSnapshots` states for a snapshot this store
/// holds nothing for: fixed text, with no part taken from the request. The table in
/// `tests/all/not_found_messages.rs` asserts the rule over a span of ids and both reporting
/// operations; here it is what the lifecycle cases read.
const SNAPSHOT_NOT_FOUND_ON_DESCRIBE: &str =
    "Unable to describe snapshot because the snapshot is not found";

/// One OpenZFS file system and its root volume, which is what every snapshot below is of.
///
/// `copy_tags` is the root volume's own `CopyTagsToSnapshots`, and `tags` the tags the file
/// system is created with — which the root volume carries when the file system copies its
/// tags to volumes. Both are stated on the create, so what a snapshot inherits is read off a
/// volume this emulator really holds.
async fn open_zfs_volume(
    router: &Emulator,
    copy_tags: bool,
    tags: &[(&str, &str)],
) -> (String, String) {
    let mut request = json!({
        "FileSystemType": "OPENZFS",
        "StorageCapacity": 64,
        "StorageType": "SSD",
        "SubnetIds": [router.subnet_a()],
        "OpenZFSConfiguration": {
            "DeploymentType": "SINGLE_AZ_1",
            "ThroughputCapacity": 64,
            "CopyTagsToVolumes": !tags.is_empty(),
            "RootVolumeConfiguration": { "CopyTagsToSnapshots": copy_tags },
        },
    });
    // The modelled `Tags` list is `length 1..50`, so a file system with no tags carries no
    // member rather than an empty list.
    if !tags.is_empty() {
        request["Tags"] = Value::Array(
            tags.iter()
                .map(|(key, value)| json!({ "Key": key, "Value": value }))
                .collect(),
        );
    }
    let created = ok(router, "CreateFileSystem", &with_client_request_token(&request)).await;
    let file_system = created["FileSystem"].clone();
    (
        file_system["FileSystemId"]
            .as_str()
            .expect("CreateFileSystem must answer a FileSystemId")
            .to_string(),
        file_system["OpenZFSConfiguration"]["RootVolumeId"]
            .as_str()
            .expect("an OpenZFS file system must report a RootVolumeId")
            .to_string(),
    )
}

/// Take one snapshot of `volume_id` named `name`, requiring it to be served, and answer the
/// stored `Snapshot` the create reported.
async fn take_snapshot(router: &MultiServiceRouter, volume_id: &str, name: &str) -> Value {
    ok(
        router,
        "CreateSnapshot",
        &with_client_request_token(&json!({ "Name": name, "VolumeId": volume_id })),
    )
    .await["Snapshot"]
        .clone()
}

/// The snapshots one `DescribeSnapshots` request reports.
async fn described(router: &MultiServiceRouter, request: &Value) -> Vec<Value> {
    ok(router, "DescribeSnapshots", request).await["Snapshots"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `SnapshotId`s one `DescribeSnapshots` request reports, in the order it reported them.
async fn described_ids(router: &MultiServiceRouter, request: &Value) -> Vec<String> {
    described(router, request)
        .await
        .iter()
        .map(|snapshot| {
            snapshot["SnapshotId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Look again until the snapshot `snapshot_id` reports `expected`, or [`SETTLE_DEADLINE`]
/// passes.
///
/// A transition this service owes the clock is never slept for: the condition is polled, so
/// the case is bounded by what the store reports and not by how fast the host runs.
async fn await_lifecycle(router: &MultiServiceRouter, snapshot_id: &str, expected: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = described(router, &json!({}))
            .await
            .into_iter()
            .find(|snapshot| snapshot["SnapshotId"] == json!(snapshot_id));
        let lifecycle = reported
            .as_ref()
            .and_then(|snapshot| snapshot["Lifecycle"].as_str())
            .unwrap_or_default()
            .to_string();
        if lifecycle == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {expected:?}: {snapshot_id} never reported it, last {reported:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Look again until the account holds no snapshot with any of `snapshot_ids`.
async fn await_gone(router: &MultiServiceRouter, snapshot_ids: &[String]) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let held = described_ids(router, &json!({})).await;
        if snapshot_ids.iter().all(|id| !held.contains(id)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case \"the snapshots left the account\": {snapshot_ids:?} are still held as {held:?}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One row of the tag table: what the volume copies, what the file system is tagged with,
/// what the create states, and the tags the stored snapshot must carry.
struct TagRow {
    case: &'static str,
    /// The root volume's own `CopyTagsToSnapshots`.
    copy_tags: bool,
    /// The tags the file system is created with, which its root volume carries when the file
    /// system copies its tags to volumes.
    file_system_tags: &'static [(&'static str, &'static str)],
    /// The tags the create states of its own.
    requested: &'static [(&'static str, &'static str)],
    /// The tags the stored snapshot must carry.
    expected: &'static [(&'static str, &'static str)],
}

/// RULE: an accepted create stores a snapshot OF the volume it names and answers the stored
/// record, whose tags are the ones the request stated — and otherwise the volume's own, when
/// that volume copies its tags to its snapshots.
///
/// The rows differ along what the rule generalises over: whether the volume copies its tags,
/// and whether the request states tags of its own.
#[tokio::test]
async fn a_created_snapshot_is_the_stored_record_a_later_read_reports() {
    let router = emulator().await;
    let rows: &[TagRow] = &[
        TagRow {
            case: "a volume that copies its tags, and a create that states none",
            copy_tags: true,
            file_system_tags: &[("owner", "storage")],
            requested: &[],
            expected: &[("owner", "storage")],
        },
        TagRow {
            case: "the same volume, and a create that states its own",
            copy_tags: true,
            file_system_tags: &[("owner", "storage")],
            requested: &[("retention", "nightly")],
            expected: &[("retention", "nightly")],
        },
        TagRow {
            case: "a volume that copies nothing, and a create that states none",
            copy_tags: false,
            file_system_tags: &[("owner", "storage")],
            requested: &[],
            expected: &[],
        },
    ];
    for row in rows {
        let TagRow {
            case,
            copy_tags,
            file_system_tags,
            requested,
            expected,
        } = row;
        let (file_system_id, volume_id) =
            open_zfs_volume(&router, *copy_tags, file_system_tags).await;
        let name = "nightly-2026-01-01";
        let mut request = json!({ "Name": name, "VolumeId": volume_id });
        if !requested.is_empty() {
            request["Tags"] = Value::Array(
                requested
                    .iter()
                    .map(|(key, value)| json!({ "Key": key, "Value": value }))
                    .collect(),
            );
        }
        let created = ok(&router, "CreateSnapshot", &with_client_request_token(&request)).await
            ["Snapshot"]
            .clone();
        let snapshot_id = created["SnapshotId"].as_str().unwrap_or_default().to_string();
        assert!(
            is_well_formed_snapshot_id(&snapshot_id),
            "case {case:?}: expected a SnapshotId matching ^((fs)?volsnap-[0-9a-f]{{8,}})$ of \
             length 11..28, got {created}"
        );
        assert_eq!(
            (
                created["Name"].clone(),
                created["VolumeId"].clone(),
                created["SnapshotType"].clone(),
                created["Lifecycle"].clone(),
                created["ResourceARN"].clone(),
            ),
            (
                json!(name),
                json!(volume_id),
                json!(OPENZFS),
                json!(CREATING),
                json!(format!(
                    "arn:aws:fsx:{REGION}:{ACCOUNT}:snapshot/{volume_id}/{snapshot_id}"
                )),
            ),
            "case {case:?}: expected the create to answer the stored snapshot, got {created}"
        );
        assert_eq!(
            tag_pairs(created.get("Tags")),
            expected
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected the tags the rule gives the snapshot, got {created}"
        );

        // The very same values come back from the store, under the ids and under each
        // modelled filter — so the answer above was the record and not a projection of the
        // request.
        for (reading, request) in [
            ("by its id", json!({ "SnapshotIds": [snapshot_id] })),
            (
                "by its volume",
                json!({ "Filters": [{ "Name": FILTER_VOLUME_ID, "Values": [volume_id] }] }),
            ),
            (
                "by its file system",
                json!({
                    "Filters": [{ "Name": FILTER_FILE_SYSTEM_ID, "Values": [file_system_id] }],
                }),
            ),
        ] {
            let read_back = described(&router, &request).await;
            assert_eq!(
                read_back.len(),
                1,
                "case {case:?}: expected the one stored snapshot {reading}, got {read_back:?}"
            );
            assert_eq!(
                read_back[0]["SnapshotId"],
                json!(snapshot_id),
                "case {case:?}: expected the stored snapshot {reading}, got {:?}",
                read_back[0]
            );
            assert_eq!(
                tag_pairs(read_back[0].get("Tags")),
                tag_pairs(created.get("Tags")),
                "case {case:?}: expected the stored tags {reading}, got {:?}",
                read_back[0]
            );
        }
    }
}

/// RULE: the clock owes a new snapshot its way to `AVAILABLE`, a delete moves the record to
/// `DELETING` and lets the clock remove it, and a snapshot never outlives the volume it is a
/// point in time of — so deleting the file system that volume belongs to takes its snapshots
/// with it.
#[tokio::test]
async fn the_clock_settles_a_snapshot_and_a_delete_or_a_gone_volume_removes_it() {
    let router = emulator().await;
    let (_file_system_id, volume_id) = open_zfs_volume(&router, false, &[]).await;
    let created = take_snapshot(&router, &volume_id, "settling").await;
    let snapshot_id = created["SnapshotId"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        created["Lifecycle"],
        json!(CREATING),
        "case \"a new snapshot\": expected it to answer while still being created, got {created}"
    );
    await_lifecycle(&router, &snapshot_id, AVAILABLE).await;

    let deleted = ok(
        &router,
        "DeleteSnapshot",
        &with_client_request_token(&json!({ "SnapshotId": snapshot_id })),
    )
    .await;
    assert_eq!(
        (deleted["SnapshotId"].clone(), deleted["Lifecycle"].clone()),
        (json!(snapshot_id), json!(DELETING)),
        "case \"a delete\": expected the snapshot on its way out, got {deleted}"
    );
    await_gone(&router, ::std::slice::from_ref(&snapshot_id)).await;
    let (status, code, message) =
        error_of(&router, "DescribeSnapshots", &json!({ "SnapshotIds": [snapshot_id] })).await;
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (400, "SnapshotNotFound", SNAPSHOT_NOT_FOUND_ON_DESCRIBE),
        "case \"a snapshot the account no longer holds\": expected the modelled refusal, got \
         {status} {code} {message:?}"
    );

    // A snapshot belongs to its volume, and a volume to its file system: deleting the file
    // system takes both with it, whatever the snapshots' own lifecycle.
    let (other_file_system, other_volume) = open_zfs_volume(&router, false, &[]).await;
    let mut taken: Vec<String> = Vec::new();
    for name in ["of-a-doomed-volume-1", "of-a-doomed-volume-2"] {
        taken.push(
            take_snapshot(&router, &other_volume, name).await["SnapshotId"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
    }
    ok(
        &router,
        "DeleteFileSystem",
        &with_client_request_token(&json!({ "FileSystemId": other_file_system })),
    )
    .await;
    await_gone(&router, &taken).await;
}

/// RULE: `DescribeSnapshots` reports the snapshots the ids name — "this parameter value
/// overrides any filters" — or every snapshot the filters admit when the request names none,
/// paged at `MaxResults` under a cursor scoped to that selection; an id this store holds
/// nothing for is `SnapshotNotFound`, a `Filter` it cannot read as a selection is
/// `BadRequest`, and so is a cursor minted for another selection.
#[tokio::test]
async fn describe_snapshots_selects_by_ids_or_filters_and_pages_its_selection() {
    let router = emulator().await;
    let (first_file_system, first_volume) = open_zfs_volume(&router, false, &[]).await;
    let (_second_file_system, second_volume) = open_zfs_volume(&router, false, &[]).await;
    let mut of_first: Vec<String> = Vec::new();
    for name in ["one", "two", "three"] {
        of_first.push(
            take_snapshot(&router, &first_volume, name).await["SnapshotId"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
    }
    let of_second = take_snapshot(&router, &second_volume, "four").await["SnapshotId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let every: Vec<String> = of_first
        .iter()
        .cloned()
        .chain([of_second.clone()])
        .collect();

    // (case, the request, the ids it must report)
    let rows: &[(&str, Value, Vec<String>)] = &[
        ("no selection at all", json!({}), every.clone()),
        (
            "the ids of one volume's snapshots",
            json!({ "SnapshotIds": of_first.clone() }),
            of_first.clone(),
        ),
        (
            "a filter on the volume",
            json!({ "Filters": [{ "Name": FILTER_VOLUME_ID, "Values": [second_volume] }] }),
            vec![of_second.clone()],
        ),
        (
            "a filter on the file system",
            json!({
                "Filters": [{ "Name": FILTER_FILE_SYSTEM_ID, "Values": [first_file_system] }],
            }),
            of_first.clone(),
        ),
        (
            "a filter naming both volumes",
            json!({
                "Filters": [{
                    "Name": FILTER_VOLUME_ID,
                    "Values": [first_volume, second_volume],
                }],
            }),
            every.clone(),
        ),
        (
            "a filter naming a volume no snapshot is of",
            json!({ "Filters": [{ "Name": FILTER_VOLUME_ID, "Values": [UNHELD_VOLUME] }] }),
            Vec::new(),
        ),
        (
            // "Set to false (default) if you want to only see the snapshots owned by your
            // Amazon Web Services account": this emulator serves one account and holds no
            // snapshot shared from another, so both values select the same snapshots.
            "every snapshot of the account, with the shared ones asked for",
            json!({ "IncludeShared": true }),
            every.clone(),
        ),
        (
            "every snapshot of the account, with the shared ones declined",
            json!({ "IncludeShared": false }),
            every.clone(),
        ),
        (
            // "This parameter value overrides any filters": the ids decide the selection, so
            // a filter that would exclude them changes nothing.
            "ids beside a filter that excludes them",
            json!({
                "SnapshotIds": [of_second.clone()],
                "Filters": [{ "Name": FILTER_VOLUME_ID, "Values": [first_volume] }],
            }),
            vec![of_second.clone()],
        ),
    ];
    for (case, request, expected) in rows {
        let reported = described_ids(&router, request).await;
        assert_eq!(
            &reported, expected,
            "case {case:?}: expected exactly {expected:?}, got {reported:?}"
        );
    }

    // Paged at `MaxResults`, with the cursor walking the same ordered selection: every page
    // but the last carries a `NextToken`, and the pages together are the selection.
    let mut walked: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    let mut pages = 0;
    loop {
        let mut request = json!({ "MaxResults": 2 });
        if let Some(token) = &next_token {
            request["NextToken"] = json!(token);
        }
        let answered = ok(&router, "DescribeSnapshots", &request).await;
        let page = answered["Snapshots"].as_array().cloned().unwrap_or_default();
        assert!(
            page.len() <= 2,
            "case \"a page of two\": expected at most what MaxResults asked for, got {page:?}"
        );
        walked.extend(
            page.iter()
                .map(|snapshot| snapshot["SnapshotId"].as_str().unwrap_or_default().to_string()),
        );
        pages += 1;
        assert!(
            pages <= every.len() + 1,
            "case \"a page of two\": the cursor never ended, walked {walked:?}"
        );
        match answered["NextToken"].as_str() {
            Some(token) => next_token = Some(token.to_string()),
            None => break,
        }
    }
    assert_eq!(
        walked, every,
        "case \"a page of two\": expected the pages to be the whole selection, got {walked:?}"
    );
    assert_eq!(
        pages, 2,
        "case \"a page of two\": expected {} snapshots over pages of two, got {pages} pages",
        every.len()
    );

    // A cursor is only meaningful over the selection it was minted for.
    let unfiltered = ok(&router, "DescribeSnapshots", &json!({ "MaxResults": 1 })).await;
    let cursor = unfiltered["NextToken"]
        .as_str()
        .expect("a selection of four over pages of one must carry a NextToken")
        .to_string();
    let (status, code, _message) = error_of(
        &router,
        "DescribeSnapshots",
        &json!({
            "MaxResults": 1,
            "NextToken": cursor,
            "Filters": [{ "Name": FILTER_VOLUME_ID, "Values": [first_volume] }],
        }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"a cursor minted for another selection\": expected the modelled refusal, got \
         {status} {code}"
    );

    // An id this store holds nothing for is a refusal, not a shorter page — and the
    // sentence it states is the same whether or not the request also named ids that exist.
    let (status, code, message) = error_of(
        &router,
        "DescribeSnapshots",
        &json!({ "SnapshotIds": [of_second, UNHELD_SNAPSHOT] }),
    )
    .await;
    assert_eq!(
        (status, code.as_str(), message.as_str()),
        (400, "SnapshotNotFound", SNAPSHOT_NOT_FOUND_ON_DESCRIBE),
        "case \"an id the store holds nothing for\": expected the modelled refusal, got \
         {status} {code} {message:?}"
    );
    assert!(
        !message.contains(UNHELD_SNAPSHOT),
        "case \"an id the store holds nothing for\": this class states no id, so \
         {UNHELD_SNAPSHOT:?} must not appear in {message:?}"
    );

    // A `Filter` carrying no name cannot be read as a selection at all.
    let (status, code, message) = error_of(
        &router,
        "DescribeSnapshots",
        &json!({ "Filters": [{ "Values": [first_volume] }] }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"a filter with no name\": expected the modelled refusal, got {status} {code}"
    );
    assert!(
        message.contains(FILTER_FILE_SYSTEM_ID) && message.contains(FILTER_VOLUME_ID),
        "case \"a filter with no name\": expected the refusal to name what this listing \
         accepts, got {message:?}"
    );
}

/// RULE: a create this store cannot accept is refused with the error the model declares for
/// that class and stores nothing, and a `ClientRequestToken` replays the snapshot its first
/// call created rather than taking a second one.
#[tokio::test]
async fn a_create_this_store_cannot_accept_is_refused_and_stores_nothing() {
    let router = emulator().await;
    let (_file_system_id, volume_id) = open_zfs_volume(&router, false, &[]).await;

    // (case, the create's body, the error code it earns, the Message it carries)
    let refused: &[(&str, Value, &str, Option<&str>)] = &[
        (
            "a VolumeId the account holds no volume for",
            json!({ "Name": "of-nothing", "VolumeId": UNHELD_VOLUME }),
            "BadRequest",
            Some("Unable to create a snapshot because the volume was not found"),
        ),
        (
            "an ONTAP configuration for a snapshot of an OpenZFS volume",
            json!({
                "Name": "with-an-ontap-configuration",
                "VolumeId": volume_id,
                "OntapConfiguration": { "SnapmirrorLabel": "daily" },
            }),
            "BadRequest",
            None,
        ),
    ];
    for (case, body, expected_code, expected_message) in refused {
        let held = described_ids(&router, &json!({})).await;
        let (status, code, message) =
            error_of(&router, "CreateSnapshot", &with_client_request_token(body)).await;
        assert_eq!(
            (status, code.as_str()),
            (400, *expected_code),
            "case {case:?}: expected the modelled refusal, got {status} {code} {message:?}"
        );
        if let Some(expected_message) = expected_message {
            assert_eq!(
                message.as_str(), *expected_message,
                "case {case:?}: expected the documented sentence, got {message:?}"
            );
        }
        assert_eq!(
            described_ids(&router, &json!({})).await,
            held,
            "case {case:?}: a refused create must store nothing"
        );
    }

    // The `@idempotencyToken` AWS documents for this operation: the same token with the same
    // parameters replays the snapshot the first call created, and with different parameters
    // it is `IncompatibleParameterError`.
    let asked = json!({
        "ClientRequestToken": "snapshot-lifecycle-token",
        "Name": "replayed",
        "VolumeId": volume_id,
    });
    let first = ok(&router, "CreateSnapshot", &asked).await["Snapshot"].clone();
    let replayed = ok(&router, "CreateSnapshot", &asked).await["Snapshot"].clone();
    assert_eq!(
        replayed["SnapshotId"], first["SnapshotId"],
        "case \"the same token with the same parameters\": expected the first call's snapshot, \
         got {replayed}"
    );
    assert_eq!(
        described_ids(&router, &json!({})).await.len(),
        1,
        "case \"the same token with the same parameters\": expected one stored snapshot"
    );
    let mut changed = asked.clone();
    changed["Name"] = json!("changed");
    let (status, code, _message) = error_of(&router, "CreateSnapshot", &changed).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "IncompatibleParameterError"),
        "case \"the same token with another name\": expected the modelled refusal, got {status} \
         {code}"
    );

    // The store is bounded per volume: a create past the bound is refused and stores
    // nothing. The bound across every volume is the same ONE write path
    // (`insert_snapshot`), and filling it would cost tens of thousands of records, so it is
    // not driven here.
    let (_crowded_file_system, crowded_volume) = open_zfs_volume(&router, false, &[]).await;
    for taken in 0..CROWDED {
        take_snapshot(&router, &crowded_volume, &format!("filling-{taken}")).await;
    }
    let held = described_ids(&router, &json!({})).await;
    let (status, code, message) = error_of(
        &router,
        "CreateSnapshot",
        &with_client_request_token(&json!({
            "Name": "one-too-many",
            "VolumeId": crowded_volume,
        })),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "BadRequest"),
        "case \"one snapshot past the volume's bound\": expected the modelled refusal, got \
         {status} {code} {message:?}"
    );
    assert!(
        message.contains(&CROWDED.to_string()),
        "case \"one snapshot past the volume's bound\": expected the refusal to name the bound, \
         got {message:?}"
    );
    assert_eq!(
        described_ids(&router, &json!({})).await,
        held,
        "case \"one snapshot past the volume's bound\": a refused create must store nothing"
    );
}

/// RULE: a snapshot carries ONE tag map, which the tagging operations work on through its own
/// `ResourceARN` exactly as they do for every other FSx resource.
#[tokio::test]
async fn the_tagging_operations_work_on_a_snapshots_own_arn() {
    let router = emulator().await;
    let (_file_system_id, volume_id) = open_zfs_volume(&router, false, &[]).await;
    let created = take_snapshot(&router, &volume_id, "tagged").await;
    let arn = created["ResourceARN"].as_str().unwrap_or_default().to_string();

    ok(
        &router,
        "TagResource",
        &json!({
            "ResourceARN": arn,
            "Tags": [
                { "Key": "owner", "Value": "storage" },
                { "Key": "retention", "Value": "nightly" },
            ],
        }),
    )
    .await;
    let listed = ok(
        &router,
        "ListTagsForResource",
        &json!({ "ResourceARN": arn }),
    )
    .await;
    assert_eq!(
        tag_pairs(listed.get("Tags")),
        vec![
            ("owner".to_string(), "storage".to_string()),
            ("retention".to_string(), "nightly".to_string()),
        ],
        "case \"a tagged snapshot\": expected the tags the call put on it, got {listed}"
    );

    ok(
        &router,
        "UntagResource",
        &json!({ "ResourceARN": arn, "TagKeys": ["owner"] }),
    )
    .await;
    let after = ok(
        &router,
        "ListTagsForResource",
        &json!({ "ResourceARN": arn }),
    )
    .await;
    assert_eq!(
        tag_pairs(after.get("Tags")),
        vec![("retention".to_string(), "nightly".to_string())],
        "case \"an untagged key\": expected only the key that was kept, got {after}"
    );

    // The snapshot the tags live on is the one the listing reports, so the tag map really is
    // the record's.
    let read_back = described(&router, &json!({ "SnapshotIds": [created["SnapshotId"]] })).await;
    assert_eq!(
        tag_pairs(read_back.first().and_then(|snapshot| snapshot.get("Tags"))),
        tag_pairs(after.get("Tags")),
        "case \"an untagged key\": expected the snapshot to report its own tag map, got \
         {read_back:?}"
    );
}

/// Whether `id` has the shape the model fixes for a snapshot id (`SnapshotId`
/// `^((fs)?volsnap-[0-9a-f]{8,})$`, `length 11..28`).
fn is_well_formed_snapshot_id(id: &str) -> bool {
    let hex = id
        .strip_prefix("fsvolsnap-")
        .or_else(|| id.strip_prefix("volsnap-"));
    hex.is_some_and(|hex| {
        (11..=28).contains(&id.len())
            && hex.len() >= 8
            && hex
                .chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_uppercase())
    })
}
