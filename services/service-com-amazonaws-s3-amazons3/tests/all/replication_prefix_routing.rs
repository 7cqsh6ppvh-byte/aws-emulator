// SPDX-License-Identifier: CC0-1.0

//! Where a write goes when a bucket carries SEVERAL prefix-filtered replication rules, and
//! how soon the round trip is done.
//!
//! The rules under test, each asserted over a table rather than over one request:
//!
//! 1. Every enabled rule replicates the keys ITS OWN selection names — "a filter that
//!    identifies the subset of objects to which the replication rule applies"
//!    (`smithy_query(query="shape",shape="ReplicationRuleFilter")`) — to the destination that
//!    same rule names, and a rule replicates nothing a second rule's filter selects. The
//!    `Priority` orders rules "whenever two or more replication rules conflict"
//!    (`smithy_query(query="doc",shape="ReplicationRule",member="Priority")`), so rules whose
//!    filters select disjoint keys route identically whatever order the priorities put them
//!    in: the rows swap the two numbers and widen the gap between them.
//! 2. The copy is byte-identical, under the same key and version id, and reads back as a
//!    `REPLICA` (`GetObjectOutput$ReplicationStatus`), while the source version settles on
//!    `COMPLETED`; a key no rule selects is copied nowhere and its source version reports no
//!    replication status at all.
//! 3. A replication settles PROMPTLY after the write that started it: the span this crate
//!    gives AWS's "Amazon S3 replicates objects asynchronously" (`PutBucketReplication`) is
//!    the same sub-second span it gives every other asynchronous completion it owes an
//!    object, so a client that writes an object and waits for the round trip is answered on
//!    about its first look instead of seconds later — and is still non-zero, so the
//!    transient state is observable.
//!
//! Every assertion drives a real HTTP request through the router, and the wait for a settled
//! replication is a poll for that CONDITION ([`super::replication_settling`]), never a fixed
//! span.

use std::time::Duration;

use service_com_amazonaws_s3_amazons3::state::{
    METADATA_TABLE_ACTIVATION_DELAY, REPLICATION_SETTLES_AFTER, RESTORE_COMPLETION_DELAY,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::object_and_tagging_roundtrip::text;
use super::replication_settling::settled_replication_status;

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// "The Amazon Resource Name (ARN) of the Identity and Access Management (IAM) role that
/// Amazon S3 assumes when replicating objects" (`ReplicationConfiguration$Role`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/s3-replication-role";

/// The `x-amz-replication-status` header both halves of a replication are read through.
const STATUS_HEADER: &str = "x-amz-replication-status";

/// The version id header a versioned write and a replica of it report.
const VERSION_HEADER: &str = "x-amz-version-id";

/// `PUT /<bucket>` then `PUT /<bucket>?versioning` — replication copies object VERSIONS, so
/// both the source and every destination keep them.
async fn versioned_bucket(router: &MultiServiceRouter, name: &str) {
    let created = send(router, "PUT", &format!("/{name}"), &[], "").await;
    assert_eq!(
        created.status,
        200,
        "the bucket {name:?} must be created, got {} with {:?}",
        created.status,
        text(&created)
    );
    let versioned = send(
        router,
        "PUT",
        &format!("/{name}?versioning"),
        &[],
        "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>",
    )
    .await;
    assert_eq!(
        versioned.status,
        200,
        "versioning must be enabled on {name:?}, got {} with {:?}",
        versioned.status,
        text(&versioned)
    );
}

/// One V2 `<Rule>`: an `ID`, the `Priority` the row names, a `Filter` naming one `Prefix`,
/// and the destination bucket's ARN.
///
/// "When you add the Filter element in the configuration, you must also add the following
/// elements: DeleteMarkerReplication, Status, and Priority" (`PutBucketReplication`'s own
/// documentation), so every rule here names all three.
fn prefix_rule(id: &str, priority: i32, prefix: &str, destination: &str) -> String {
    format!(
        "<Rule><ID>{id}</ID><Priority>{priority}</Priority>\
         <Filter><Prefix>{prefix}</Prefix></Filter><Status>Enabled</Status>\
         <DeleteMarkerReplication><Status>Disabled</Status></DeleteMarkerReplication>\
         <Destination><Bucket>arn:aws:s3:::{destination}</Bucket></Destination></Rule>"
    )
}

/// `PUT /<bucket>?replication` with the two rules of one row.
async fn put_replication(router: &MultiServiceRouter, bucket: &str, rules: &str) -> Answer {
    let body = format!(
        "<ReplicationConfiguration xmlns=\"{XMLNS}\"><Role>{ROLE_ARN}</Role>{rules}\
         </ReplicationConfiguration>"
    );
    send(router, "PUT", &format!("/{bucket}?replication"), &[], &body).await
}

/// `PUT /<bucket>/<key>` — `PutObject` of arbitrary bytes.
async fn put_object(router: &MultiServiceRouter, bucket: &str, key: &str, body: &[u8]) -> Answer {
    send_bytes(
        router,
        "PUT",
        &format!("/{bucket}/{key}"),
        &[("content-type", "application/octet-stream")],
        body,
    )
    .await
}

/// `GET /<bucket>/<key>` — `GetObject`, of the current version.
async fn get_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}/{key}"), &[], "").await
}

/// `HEAD /<bucket>/<key>` — `HeadObject`, which is how a client watches a replication.
async fn head_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Answer {
    send(router, "HEAD", &format!("/{bucket}/{key}"), &[], "").await
}

/// The keys `ListObjectsV2` reports for `bucket`.
async fn listed_keys(router: &MultiServiceRouter, bucket: &str) -> Vec<String> {
    let listing = send(router, "GET", &format!("/{bucket}?list-type=2"), &[], "").await;
    assert_eq!(
        listing.status,
        200,
        "the listing of {bucket:?} must be served, got {} with {:?}",
        listing.status,
        text(&listing)
    );
    listing.elements("Key")
}

/// One row of the routing table: which priority each of the two rules carries.
struct PriorityOrder {
    case: &'static str,
    east: i32,
    west: i32,
}

/// The rows differ along the one member that orders the rules, which is what the rule above
/// says the routing does NOT depend on: either rule first, and the two numbers far apart in
/// either direction. "The higher the number, the higher the priority"
/// (`smithy_query(query="doc",shape="ReplicationRule",member="Priority")`), and the numbers a
/// container names are distinct.
const PRIORITY_ORDERS: [PriorityOrder; 4] = [
    PriorityOrder {
        case: "east ahead of west",
        east: 1,
        west: 2,
    },
    PriorityOrder {
        case: "west ahead of east",
        east: 2,
        west: 1,
    },
    PriorityOrder {
        case: "east at the bottom of the range, west far above it",
        east: 0,
        west: 1_000,
    },
    PriorityOrder {
        case: "west at the bottom of the range, east far above it",
        east: 1_000,
        west: 0,
    },
];

/// One row of the key table: the key written, which destination its own rule names (or
/// `None` for a key no rule selects), and the bytes the write carries.
struct Routed {
    key: &'static str,
    /// `Some(destination)` is the ONE bucket the key is copied into; `None` is a key outside
    /// every rule's filter, which is copied nowhere.
    into: Option<&'static str>,
    body: &'static [u8],
}

/// The source bucket of every row.
const SOURCE: &str = "prefix-routing-source";

/// The destination the `east/` rule names.
const EAST: &str = "prefix-routing-east";

/// The destination the `west/` rule names.
const WEST: &str = "prefix-routing-west";

/// The keys written in every row: one under each rule's prefix, a second key under one of
/// them (so the routing is not a one-key coincidence), and one under neither.
const ROUTED_KEYS: [Routed; 4] = [
    Routed {
        key: "east/first.txt",
        into: Some(EAST),
        body: b"the east feed's first object",
    },
    Routed {
        key: "west/first.txt",
        into: Some(WEST),
        body: b"the west feed's first object, which is a different length",
    },
    Routed {
        key: "east/nested/second.bin",
        into: Some(EAST),
        body: &[0u8, 255, 7, 7, 255, 0],
    },
    Routed {
        key: "north/first.txt",
        into: None,
        body: b"outside every rule's filter",
    },
];

#[tokio::test]
async fn each_prefix_filtered_rule_routes_only_its_own_keys_whatever_the_priorities() {
    for order in PRIORITY_ORDERS {
        let case = order.case;
        let router = router();
        for bucket in [SOURCE, EAST, WEST] {
            versioned_bucket(&router, bucket).await;
        }

        let rules = format!(
            "{}{}",
            prefix_rule("east-feed", order.east, "east/", EAST),
            prefix_rule("west-feed", order.west, "west/", WEST)
        );
        let configured = put_replication(&router, SOURCE, &rules).await;
        assert_eq!(
            configured.status,
            200,
            "case {case:?}: the configuration must be accepted, got {} with {:?}",
            configured.status,
            text(&configured)
        );

        // Read back, because the routing below is only about the configuration the bucket
        // really carries: both rules, each with the priority this row named.
        let reported = send(&router, "GET", &format!("/{SOURCE}?replication"), &[], "").await;
        assert_eq!(
            reported.status,
            200,
            "case {case:?}: the configuration must read back, got {} with {:?}",
            reported.status,
            text(&reported)
        );
        assert_eq!(
            reported.elements("ID"),
            vec!["east-feed".to_string(), "west-feed".to_string()],
            "case {case:?}: expected both rules to be reported, got {:?}",
            text(&reported)
        );
        assert_eq!(
            reported.elements("Priority"),
            vec![order.east.to_string(), order.west.to_string()],
            "case {case:?}: expected the priorities this row named, got {:?}",
            text(&reported)
        );

        for routed in &ROUTED_KEYS {
            let key = routed.key;
            let written = put_object(&router, SOURCE, key, routed.body).await;
            assert_eq!(
                written.status,
                200,
                "case {case:?}: the write of {key:?} must be accepted, got {} with {:?}",
                written.status,
                text(&written)
            );
            let version = written.header(VERSION_HEADER).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a versioned write of {key:?} must report a version id, got \
                     headers {:?}",
                    written.headers
                )
            });

            let Some(destination) = routed.into else {
                // A key no rule selects is replicated nowhere, so its source version carries
                // no replication at all and neither destination holds it.
                let source = head_object(&router, SOURCE, key).await;
                assert_eq!(
                    source.header(STATUS_HEADER),
                    None,
                    "case {case:?}: expected {key:?} to carry no replication status, got {:?}",
                    source.header(STATUS_HEADER)
                );
                for elsewhere in [EAST, WEST] {
                    let absent = get_object(&router, elsewhere, key).await;
                    assert_eq!(
                        absent.status,
                        404,
                        "case {case:?}: expected {key:?} to be absent from {elsewhere:?}, got {} \
                         with {:?}",
                        absent.status,
                        text(&absent)
                    );
                }
                continue;
            };

            let settled = settled_replication_status(
                || async { head_object(&router, SOURCE, key).await.header(STATUS_HEADER) },
                &format!("case {case:?}: the source version of {key:?}"),
            )
            .await;
            assert_eq!(
                settled, "COMPLETED",
                "case {case:?}: expected the replication of {key:?} to complete, got {settled:?}"
            );

            // The replica: in the destination its OWN rule names, byte-identical, under the
            // same key and version id, and reading back as a replica.
            let replica = get_object(&router, destination, key).await;
            assert_eq!(
                replica.status,
                200,
                "case {case:?}: expected {key:?} to be replicated into {destination:?}, got {} \
                 with {:?}",
                replica.status,
                text(&replica)
            );
            assert_eq!(
                replica.body.as_ref(),
                routed.body,
                "case {case:?}: expected the replica of {key:?} to carry the source's bytes, got \
                 {:?}",
                replica.body
            );
            assert_eq!(
                replica.header(STATUS_HEADER).as_deref(),
                Some("REPLICA"),
                "case {case:?}: expected the copy of {key:?} to report REPLICA, got {:?}",
                replica.header(STATUS_HEADER)
            );
            assert_eq!(
                replica.header(VERSION_HEADER).as_deref(),
                Some(version.as_str()),
                "case {case:?}: expected the replica of {key:?} under the source's version id \
                 {version:?}, got {:?}",
                replica.header(VERSION_HEADER)
            );

            // And in NO other destination: neither readable nor listable there.
            let other = match destination == EAST {
                true => WEST,
                false => EAST,
            };
            let absent = get_object(&router, other, key).await;
            assert_eq!(
                absent.status,
                404,
                "case {case:?}: expected {key:?} to be absent from {other:?}, got {} with {:?}",
                absent.status,
                text(&absent)
            );
            let headed = head_object(&router, other, key).await;
            assert_eq!(
                headed.status,
                404,
                "case {case:?}: expected {key:?} not to be headable in {other:?}, got {}",
                headed.status
            );
            let listed = listed_keys(&router, other).await;
            assert!(
                !listed.contains(&key.to_string()),
                "case {case:?}: expected {other:?} not to list {key:?}, got {listed:?}"
            );
        }

        // Each destination holds exactly the keys its own rule's prefix selected.
        for (destination, expected) in [
            (EAST, vec!["east/first.txt", "east/nested/second.bin"]),
            (WEST, vec!["west/first.txt"]),
        ] {
            let mut listed = listed_keys(&router, destination).await;
            listed.sort();
            let mut wanted: Vec<String> = expected.iter().map(|key| key.to_string()).collect();
            wanted.sort();
            assert_eq!(
                listed, wanted,
                "case {case:?}: expected {destination:?} to hold exactly its own rule's keys, \
                 got {listed:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_asynchronous_completion_this_crate_owes_an_object_falls_due_promptly() {
    // (what the span is owed for, the span). Every asynchronous completion the object plane
    // of this crate owes: the replication status a write settles on, the temporary copy a
    // `RestoreObject` initiates, and the metadata table a configuration provisions.
    let spans: [(&str, Duration); 3] = [
        ("a replication settling", REPLICATION_SETTLES_AFTER),
        ("a restored copy becoming available", RESTORE_COMPLETION_DELAY),
        ("a metadata table becoming active", METADATA_TABLE_ACTIVATION_DELAY),
    ];
    for (owed, span) in spans {
        assert!(
            span > Duration::ZERO,
            "case {owed:?}: the span must not be zero, or the transient state is never \
             observable, got {span:?}"
        );
        assert!(
            span < Duration::from_secs(1),
            "case {owed:?}: expected a sub-second span, so a client waiting for it is answered \
             on about its first look, got {span:?}"
        );
    }
}
