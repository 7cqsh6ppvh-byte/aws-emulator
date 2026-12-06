// SPDX-License-Identifier: CC0-1.0

//! What a stack's deletion leaves in Amazon EC2 for each `DeletionPolicy` an
//! `AWS::EC2::Volume` carries, driven over the assembled emulator the way a client drives it.
//!
//! RULE: **a resource type that supports snapshots is snapshotted by CloudFormation BEFORE it
//! is deleted when its declaration carries `DeletionPolicy: Snapshot` — "for resources that
//! support snapshots, CloudFormation creates a snapshot for the resource before deleting it" —
//! and where the owning service takes that snapshot through a call of ITS OWN rather than as a
//! member of its delete, CloudFormation makes that call, so the deletion leaves EXACTLY ONE
//! snapshot of the resource, held by the service that owns the resource, reported by that
//! service's own reads, carrying the facts of THAT resource and settling in the state that
//! service's clock owes it.** The other values of the attribute are the same rule's other
//! half: `Retain` "keeps the resource without deleting the resource or its contents", so
//! nothing is snapshotted and nothing is deleted, and `Delete` — the documented default for a
//! resource of this kind, and what a declaration stating no policy gets — "deletes the
//! resource and all its content", leaving neither the resource nor a snapshot of it.
//!
//! `AWS::EC2::Volume` is the type that exercises the standalone-call half: `ec2:DeleteVolume`
//! models only `VolumeId`
//! (`smithy_query(query="operation",operation="DeleteVolume",model_path="services/\
//! service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json")`), so
//! the snapshot cannot ride on the delete; it is an `ec2:CreateSnapshot` of the volume, whose
//! `Snapshot` output reports `VolumeId`, `VolumeSize`, `State` and `Progress` read off the
//! source volume and that service's clock. Every assertion below therefore reads the outcome
//! back through Amazon EC2's own wire — `DescribeSnapshots` filtered on the source volume, and
//! again by the snapshot's own id, plus `DescribeVolumes` on the volume — so what is checked
//! is what a client sees after the stack is gone.
//!
//! The rows are volumes of ONE stack that differ along what the rule generalises over: the
//! policy the declaration carries (`Snapshot`, `Retain`, `Delete`, and none at all, which is
//! the catalog the `DeletionPolicy` attribute documents besides `RetainExceptOnCreate` —
//! covered on its own by
//! `services/service-com-amazonaws-cloudformation-cloudformation/tests/all/\
//! cloudformation_retained_resources_and_rollback_reporting.rs`), the volume's size and its
//! volume type. Two snapshotted volumes of DIFFERENT sizes sit in the same stack, so a
//! snapshot reported with a sibling's size, or an id nothing was taken of, fails a row.
//!
//! Beside the data, the stack's own event trail is read: the resource whose policy deleted it
//! records `DELETE_COMPLETE`, and the `Retain` resource records `DELETE_SKIPPED` and never
//! `DELETE_COMPLETE` — a resource CloudFormation did not delete is not reported as deleted.
//!
//! The router built here, the two query wires it calls over and the volume and snapshot reads it
//! judges an outcome by are shared with the suite that drives the same rule through a
//! REPLACEMENT (`cloudformation_ec2_volume_snapshot_on_replacement.rs`): one reading of a
//! volume, of a snapshot and of a settled stack, so the two suites cannot disagree about what
//! they read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
use super::query_wire::{
    block_of, element, elements, form_encode, items_of, members_of, opt_element, outputs_of,
};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// How long a poll of a condition waits between reads, and the point past which the condition
/// is taken to be unreachable. Generous: every span this suite waits on (a stack's own, and the
/// one Amazon EC2 gives a `pending` snapshot) is a small fraction of it, so a loaded host does
/// not decide the outcome.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const SETTLE_BUDGET: Duration = Duration::from_secs(45);

/// The stack every row is declared in, and the template parameter its zone travels as.
const STACK_NAME: &str = "volume-deletion-policies";
const ZONE_PARAMETER: &str = "Az";

/// The resource status a deletion records for a resource it DELETED, and the one it records
/// for a resource whose policy told it to keep the resource instead.
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";

/// The state a finished snapshot reports and the progress that goes with it, from the modelled
/// `SnapshotState` catalog (`smithy_query(query="shape",shape="SnapshotState")`): a snapshot
/// that reaches it is one a restore can be driven from.
const SNAPSHOT_COMPLETED: &str = "completed";
pub(crate) const SNAPSHOT_PROGRESS_COMPLETED: &str = "100%";

/// The state Amazon EC2 reports for a volume that is usable
/// (`smithy_query(query="shape",shape="VolumeState")`).
pub(crate) const VOLUME_AVAILABLE: &str = "available";

/// The tag key every declared volume carries, so the tags a `Retain` volume keeps are the
/// ones its declaration stated rather than ones the stack happened to add.
const NAME_TAG: &str = "Name";
const POLICY_TAG: &str = "Policy";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
pub(crate) fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request and what each handler reads its Region from. The signature is never checked:
/// this router runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One form-encoded call on a query wire, as its HTTP status and body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    host: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one CloudFormation operation over its awsQuery wire.
pub(crate) async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(
        router,
        "cloudformation",
        &format!("cloudformation.{REGION}.amazonaws.com"),
        "2010-05-15",
        action,
        members,
    )
    .await
}

/// Call one Amazon EC2 operation over its ec2Query wire.
pub(crate) async fn ec2(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(
        router,
        "ec2",
        &format!("ec2.{REGION}.amazonaws.com"),
        "2016-11-15",
        action,
        members,
    )
    .await
}

/// One row: the volume a declaration states, the policy it carries, and what the stack's
/// deletion has to leave behind in Amazon EC2 for it.
struct PolicyRow {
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
    /// The `DeletionPolicy` the declaration carries, or `None` for one that states none.
    policy: Option<&'static str>,
    /// How many snapshots OF THIS VOLUME the deletion must leave.
    snapshots: usize,
    /// Whether Amazon EC2 still holds the volume afterwards.
    keeps_the_volume: bool,
    /// The status the stack's event trail records against the resource.
    delete_status: &'static str,
}

/// The class the rule covers: the values a `DeletionPolicy` takes on a snapshot-supporting
/// type, over volumes that differ in size and in volume type — so a snapshot reported with a
/// sibling's facts fails its row.
const POLICY_ROWS: &[PolicyRow] = &[
    PolicyRow {
        case: "a 1 GiB gp3 volume under Snapshot",
        logical: "SnapVol",
        size: 1,
        volume_type: "gp3",
        policy: Some("Snapshot"),
        snapshots: 1,
        keeps_the_volume: false,
        delete_status: DELETE_COMPLETE,
    },
    PolicyRow {
        case: "a 6 GiB gp2 volume under Snapshot, beside a smaller snapshotted sibling",
        logical: "BigSnapVol",
        size: 6,
        volume_type: "gp2",
        policy: Some("Snapshot"),
        snapshots: 1,
        keeps_the_volume: false,
        delete_status: DELETE_COMPLETE,
    },
    PolicyRow {
        case: "a 2 GiB gp3 volume under Retain",
        logical: "KeepVol",
        size: 2,
        volume_type: "gp3",
        policy: Some("Retain"),
        snapshots: 0,
        keeps_the_volume: true,
        delete_status: DELETE_SKIPPED,
    },
    PolicyRow {
        case: "a 3 GiB gp3 volume under Delete",
        logical: "DropVol",
        size: 3,
        volume_type: "gp3",
        policy: Some("Delete"),
        snapshots: 0,
        keeps_the_volume: false,
        delete_status: DELETE_COMPLETE,
    },
    PolicyRow {
        case: "a 1 GiB gp3 volume stating no DeletionPolicy, which is the documented default",
        logical: "PlainVol",
        size: 1,
        volume_type: "gp3",
        policy: None,
        snapshots: 0,
        keeps_the_volume: false,
        delete_status: DELETE_COMPLETE,
    },
];

/// The output key a row's volume id is published under.
fn output_key(row: &PolicyRow) -> String {
    format!("{}Id", row.logical)
}

/// The template the suite deploys: one `AWS::EC2::Volume` per row, each in the zone the
/// parameter names, each carrying its own tags, and each publishing the id Amazon EC2 minted
/// for it ("Ref returns the volume ID").
fn template() -> Value {
    let mut resources = serde_json::Map::new();
    let mut outputs = serde_json::Map::new();
    for row in POLICY_ROWS {
        let mut declaration = json!({
            "Type": "AWS::EC2::Volume",
            "Properties": {
                "AvailabilityZone": { "Ref": ZONE_PARAMETER },
                "Size": row.size,
                "VolumeType": row.volume_type,
                "Tags": [
                    { "Key": NAME_TAG, "Value": row.logical },
                    { "Key": POLICY_TAG, "Value": row.policy.unwrap_or("default") },
                ],
            },
        });
        if let Some(policy) = row.policy {
            declaration["DeletionPolicy"] = json!(policy);
        }
        resources.insert(row.logical.to_string(), declaration);
        outputs.insert(
            output_key(row),
            json!({ "Value": { "Ref": row.logical } }),
        );
    }
    json!({
        "Parameters": { ZONE_PARAMETER: { "Type": "String" } },
        "Resources": resources,
        "Outputs": outputs,
    })
}

/// The first zone Amazon EC2 reports as `available`, which is where every volume is declared:
/// the zone comes from the service rather than from a constant, so the stack asks for one this
/// emulator really serves.
async fn first_available_zone(router: &MultiServiceRouter) -> String {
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
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("expected EC2 to report an available zone, got {body}"))
}

/// Read a stack by its own id until it reports a status that is no longer in progress, and
/// answer that status. Waits for the CONDITION, not for a span: the deadline is only the point
/// past which the stack is taken never to settle.
pub(crate) async fn settled_status(
    router: &MultiServiceRouter,
    case: &str,
    stack_id: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeStacks to succeed, got HTTP {status} with body \
             {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stack to settle, it reports {reported:?} in {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every `(logical id, resource status)` the stack's event trail carries, in the order the
/// stream reports them.
async fn resource_events(router: &MultiServiceRouter, stack_id: &str) -> Vec<(String, String)> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack_id)]).await;
    assert_eq!(
        status, 200,
        "expected DescribeStackEvents to succeed, got HTTP {status} with body {body}"
    );
    members_of(&body)
        .into_iter()
        .filter_map(|event| {
            Some((
                opt_element(event, "LogicalResourceId")?,
                opt_element(event, "ResourceStatus")?,
            ))
        })
        .collect()
}

/// The snapshot ids Amazon EC2 holds OF one volume, read through the filtered listing a client
/// polls with: its own snapshots, narrowed by the source volume.
pub(crate) async fn snapshot_ids_of(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
) -> Vec<String> {
    let (status, body) = ec2(
        router,
        "DescribeSnapshots",
        &[
            ("Owner.1", "self"),
            ("Filter.1.Name", "volume-id"),
            ("Filter.1.Value.1", volume_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeSnapshots to succeed, got HTTP {status} with body \
         {body}"
    );
    elements(&body, "snapshotId")
}

/// The members Amazon EC2 reports for ONE snapshot, read by the snapshot's own id — the read a
/// restore flow uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportedSnapshot {
    pub(crate) snapshot_id: String,
    pub(crate) volume_id: String,
    pub(crate) volume_size: String,
    pub(crate) state: String,
    pub(crate) progress: String,
    pub(crate) start_time: String,
    pub(crate) description: String,
}

/// Read one snapshot by its id, so every member asserted is one that read reported.
pub(crate) async fn snapshot_by_id(
    router: &MultiServiceRouter,
    case: &str,
    snapshot_id: &str,
) -> ReportedSnapshot {
    let (status, body) = ec2(router, "DescribeSnapshots", &[("SnapshotId.1", snapshot_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the snapshot {snapshot_id} to be addressable by its id, got \
         HTTP {status} with body {body}"
    );
    let text = |tag: &str| opt_element(&body, tag).unwrap_or_default();
    ReportedSnapshot {
        snapshot_id: text("snapshotId"),
        volume_id: text("volumeId"),
        volume_size: text("volumeSize"),
        state: text("status"),
        progress: text("progress"),
        start_time: text("startTime"),
        description: text("description"),
    }
}

/// Look again until Amazon EC2 reports `expected` snapshots of `volume_id`, every one of them
/// in the state its clock owes a finished snapshot, and answer what it reported. Waits for the
/// CONDITION: the deadline is only the point past which the snapshots are taken never to
/// arrive.
pub(crate) async fn snapshots_settled(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    expected: usize,
) -> Vec<ReportedSnapshot> {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let ids = snapshot_ids_of(router, case, volume_id).await;
        let mut reported = Vec::new();
        for snapshot_id in &ids {
            reported.push(snapshot_by_id(router, case, snapshot_id).await);
        }
        if reported.len() == expected
            && reported
                .iter()
                .all(|snapshot| snapshot.state == SNAPSHOT_COMPLETED)
        {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected Amazon EC2 to hold {expected} completed snapshot(s) of \
             {volume_id}, it reports {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every snapshot id the calling account holds, read through the unfiltered listing.
pub(crate) async fn every_snapshot_of_the_account(
    router: &MultiServiceRouter,
    case: &str,
) -> BTreeSet<String> {
    let (status, body) = ec2(router, "DescribeSnapshots", &[("Owner.1", "self")]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the account-wide DescribeSnapshots to succeed, got HTTP \
         {status} with body {body}"
    );
    elements(&body, "snapshotId").into_iter().collect()
}

/// The block Amazon EC2 reports for one volume, with the HTTP status the read answered.
pub(crate) async fn describe_volume(
    router: &MultiServiceRouter,
    volume_id: &str,
) -> (u16, String) {
    ec2(router, "DescribeVolumes", &[("VolumeId.1", volume_id)]).await
}

/// The tags a reported volume carries, as the key/value map a client reads its `tagSet` as —
/// an ec2Query list, so each pair is read from the `<item>` carrying BOTH halves.
fn volume_tags(described: &str) -> BTreeMap<String, String> {
    let Some(set) = block_of(described, "tagSet") else {
        return BTreeMap::new();
    };
    items_of(set)
        .into_iter()
        .filter_map(|entry| {
            Some((
                opt_element(entry, "key")?,
                opt_element(entry, "value").unwrap_or_default(),
            ))
        })
        .collect()
}

#[tokio::test]
async fn a_stack_deletion_leaves_the_volume_snapshots_its_policies_ask_for() {
    let router = build_router();
    let zone = first_available_zone(&router).await;
    let body_of_the_template = template().to_string();

    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", STACK_NAME),
            ("TemplateBody", &body_of_the_template),
            ("Parameters.member.1.ParameterKey", ZONE_PARAMETER),
            ("Parameters.member.1.ParameterValue", &zone),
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
        "expected the create to complete, got {settled:?}; the stack's events: {:?}",
        resource_events(&router, &stack_id).await
    );

    // The ids the stack published, and the volume each row's declaration really produced in
    // Amazon EC2: every assertion after the deletion is made against THESE.
    let (status, described) =
        cloudformation(&router, "DescribeStacks", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "expected DescribeStacks to succeed, got HTTP {status} with body {described}"
    );
    let outputs = outputs_of(&described);
    let mut volumes: Vec<String> = Vec::new();
    for row in POLICY_ROWS {
        let case = row.case;
        let key = output_key(row);
        let volume_id = outputs.get(&key).cloned().unwrap_or_default();
        assert!(
            volume_id.starts_with("vol-"),
            "case {case:?}: expected the stack to publish the volume id EC2 minted as {key}, \
             got {outputs:?}"
        );
        let (status, reported) = describe_volume(&router, &volume_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected EC2 to hold {volume_id}, got HTTP {status} with body \
             {reported}"
        );
        let size = opt_element(&reported, "size").unwrap_or_default();
        assert_eq!(
            size,
            row.size.to_string(),
            "case {case:?}: expected EC2 to hold the declared size for {volume_id}, got \
             {size:?}"
        );
        let zone_reported = opt_element(&reported, "availabilityZone").unwrap_or_default();
        assert_eq!(
            zone_reported, zone,
            "case {case:?}: expected {volume_id} to sit in the declared zone, got \
             {zone_reported:?}"
        );
        // The baseline: the snapshot a policy leaves is the DELETION's, so no snapshot of any
        // volume exists before it.
        let before = snapshot_ids_of(&router, case, &volume_id).await;
        assert!(
            before.is_empty(),
            "case {case:?}: expected no snapshot of {volume_id} before the deletion, got \
             {before:?}"
        );
        volumes.push(volume_id);
    }
    let distinct: BTreeSet<&String> = volumes.iter().collect();
    assert_eq!(
        distinct.len(),
        POLICY_ROWS.len(),
        "expected one volume of its own per declaration, got {volumes:?}"
    );

    let (status, body) = cloudformation(&router, "DeleteStack", &[("StackName", &stack_id)]).await;
    assert_eq!(
        status, 200,
        "expected DeleteStack to succeed, got HTTP {status} with body {body}"
    );
    let settled = settled_status(&router, "the deletion", &stack_id).await;
    assert_eq!(
        settled, DELETE_COMPLETE,
        "expected the deletion to complete, got {settled:?}; the stack's events: {:?}",
        resource_events(&router, &stack_id).await
    );

    // What the deletion RECORDED per resource: the ones it deleted are reported complete, and
    // the retained one is reported skipped and never complete.
    let events = resource_events(&router, &stack_id).await;
    for row in POLICY_ROWS {
        let case = row.case;
        let recorded: Vec<&String> = events
            .iter()
            .filter(|(logical, _)| logical == row.logical)
            .map(|(_, status)| status)
            .collect();
        assert!(
            recorded.iter().any(|status| *status == row.delete_status),
            "case {case:?}: expected {} to record {}, got {recorded:?}",
            row.logical,
            row.delete_status
        );
        if row.keeps_the_volume {
            assert!(
                !recorded.iter().any(|status| *status == DELETE_COMPLETE),
                "case {case:?}: expected {} never to be reported {DELETE_COMPLETE}, got \
                 {recorded:?}",
                row.logical
            );
        }
    }

    // ...and what it left in the service that OWNS the data: the snapshots the policies asked
    // for, each a snapshot of ITS OWN volume, settling in the state that service's clock owes
    // it. The snapshotted rows are read first, so the rows that must have NO snapshot are
    // judged once every snapshot this teardown took has already arrived.
    let mut left_behind: BTreeSet<String> = BTreeSet::new();
    for (row, volume_id) in POLICY_ROWS.iter().zip(&volumes) {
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
                "case {case:?}: expected the snapshot to report {volume_id}'s own size ({}), \
                 got {snapshot:?}",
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
            // ...and it names the resource whose contents it holds, which is the provenance
            // CloudFormation asks the owning service for the snapshot under.
            assert!(
                snapshot.description.contains(volume_id.as_str()),
                "case {case:?}: expected the snapshot's description to name {volume_id}, got \
                 {snapshot:?}"
            );
            left_behind.insert(snapshot.snapshot_id.clone());
        }
        // A read of a snapshot changes nothing about it: the second read agrees with the
        // first.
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
    for (row, volume_id) in POLICY_ROWS.iter().zip(&volumes) {
        if row.snapshots > 0 {
            continue;
        }
        let case = row.case;
        let after = snapshot_ids_of(&router, case, volume_id).await;
        assert!(
            after.is_empty(),
            "case {case:?}: expected the deletion to leave no snapshot of {volume_id}, got \
             {after:?}"
        );
    }

    // Exactly those snapshots and no others, so none was invented for a volume no policy
    // covered.
    let held = every_snapshot_of_the_account(&router, "the whole account").await;
    assert_eq!(
        held, left_behind,
        "expected the account to hold exactly the snapshots the policies asked for, got \
         {held:?}"
    );

    // ...and what the deletion left of each VOLUME: `Retain` keeps it, exactly as it was and
    // still carrying the tags its declaration stated; every other policy takes it away.
    for (row, volume_id) in POLICY_ROWS.iter().zip(&volumes) {
        let case = row.case;
        let (status, reported) = describe_volume(&router, volume_id).await;
        if row.keeps_the_volume {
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
            let tags = volume_tags(&reported);
            assert_eq!(
                tags.get(NAME_TAG).map(String::as_str),
                Some(row.logical),
                "case {case:?}: expected the retained {volume_id} to keep its declared tags, \
                 got {tags:?}"
            );
            assert_eq!(
                tags.get(POLICY_TAG).map(String::as_str),
                row.policy,
                "case {case:?}: expected the retained {volume_id} to keep its declared tags, \
                 got {tags:?}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected EC2 to hold no volume for {volume_id} after the \
                 deletion, got HTTP {status} with body {reported}"
            );
            let code = opt_element(&reported, "Code").unwrap_or_default();
            assert_eq!(
                code, "InvalidVolume.NotFound",
                "case {case:?}: expected the deleted {volume_id} to be refused as not found, \
                 got {code:?} in {reported}"
            );
        }
    }
}
