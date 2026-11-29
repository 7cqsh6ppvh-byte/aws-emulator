// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH objects a replication rule covers and WHAT a replica keeps in
//! step with its source.
//!
//! Every assertion drives a real HTTP request through the router (the harness
//! [`super::bucket_lifecycle`] owns), so what is pinned is the wire behaviour. The replication
//! this suite reads is the one [`super::object_replication`] pins the shape of: a write into a
//! bucket carrying a configuration copies the version it wrote to each covering rule's
//! destination.
//!
//! The rules under test, with their sources:
//!
//! * "By default, Amazon S3 doesn't replicate objects that are stored at rest using server-side
//!   encryption with KMS keys. To replicate Amazon Web Services KMS-encrypted objects, add the
//!   following: `SourceSelectionCriteria`, `SseKmsEncryptedObjects`, `Status`,
//!   `EncryptionConfiguration`, and `ReplicaKmsKeyID`" (`PutBucketReplication`'s own
//!   documentation): such an object is covered only by a rule that OPTS IN to it, so until one
//!   does the destination holds no replica of it and the source version reports no
//!   `x-amz-replication-status` at all — "if your request doesn't involve a replication
//!   configuration there's no header" (`GetObjectOutput$ReplicationStatus`). An object stored
//!   under any other encryption is covered by the rule's key selection alone.
//! * A replica keeps in step with its source: what a later call changes about a replicated
//!   version — its access control list, its tag set and, where the destination locks objects,
//!   its Object Lock retention and legal hold — reaches the copy, which is why a replica of a
//!   version under a legal hold carries that hold. A replica is never replicated itself, so an
//!   ACL set on the COPY stays there.
//! * "If you are using an earlier version of the replication configuration, Amazon S3 handles
//!   replication of delete markers differently" (`PutBucketReplication`'s own documentation,
//!   pointing at *Backward Compatibility*): a rule of that earlier schema — the one scoped by
//!   the deprecated bare `Prefix` — replicates the delete markers a caller's delete lays, while
//!   a rule of the later schema replicates them only where its `DeleteMarkerReplication`
//!   `Status` asks for it ("specifies whether Amazon S3 replicates delete markers",
//!   `DeleteMarkerReplication`).

use service_com_amazonaws_s3_amazons3::state::{
    LEGAL_HOLD_ON_STATUS, PERMISSION_READ, REPLICATION_STATUS_REPLICA,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_acl::{reported_grants, user_grant, ReportedGrant};
use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::bucket_ownership_controls::put_ownership_controls;
use super::object_acl::{get_object_acl, put_object_acl};
use super::object_and_tagging_roundtrip::{get_object, put_object, text};
use super::object_legal_hold::{lock_enabled_bucket, put_object_legal_hold};
use super::object_tagging::{get_object_tagging, put_object_tagging};

/// The `Role` every configuration in this suite names.
const ROLE: &str = "arn:aws:iam::000000000000:role/s3-replication-role";

/// The header a replication reports a version's outcome in
/// (`GetObjectOutput$ReplicationStatus`).
const STATUS_HEADER: &str = "x-amz-replication-status";

/// The header a write states the server-side encryption of its object with.
const ENCRYPTION_HEADER: &str = "x-amz-server-side-encryption";

/// The header a write states an Object Lock legal hold with
/// (`PutObjectRequest$ObjectLockLegalHoldStatus`).
const LEGAL_HOLD_HEADER: &str = "x-amz-object-lock-legal-hold";

/// A KMS key ARN a rule names as the key its replicas are sealed under: the opt-in needs one
/// ("`ReplicaKmsKeyID` … for the destination bucket",
/// `EncryptionConfiguration$ReplicaKmsKeyID`).
const REPLICA_KEY: &str =
    "arn:aws:kms:us-east-1:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// A bucket with versioning enabled — the state a replication configuration requires of both
/// ends of a replication.
async fn versioned_bucket(router: &MultiServiceRouter, name: &str) {
    let created = send(router, "PUT", &format!("/{name}"), &[], "").await;
    assert_eq!(
        created.status, 200,
        "the bucket {name:?} must be created first, got {} with {:?}",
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
        versioned.status, 200,
        "versioning must be enabled on {name:?}, got {} with {:?}",
        versioned.status,
        text(&versioned)
    );
}

/// `PUT /<bucket>?replication` with ONE rule replicating the whole bucket to `destination`,
/// carrying `members` (a `SourceSelectionCriteria`, a `Prefix`, a `Filter`, a
/// `DeleteMarkerReplication`, …) between its `Status` and its `Destination`, and
/// `destination_members` inside that destination.
async fn put_replication(
    router: &MultiServiceRouter,
    source: &str,
    destination: &str,
    members: &str,
    destination_members: &str,
) -> Answer {
    let body = format!(
        "<ReplicationConfiguration><Role>{ROLE}</Role>\
         <Rule><ID>only-rule</ID><Status>Enabled</Status>{members}\
         <Destination><Bucket>arn:aws:s3:::{destination}</Bucket>{destination_members}\
         </Destination></Rule></ReplicationConfiguration>"
    );
    let applied = send(
        router,
        "PUT",
        &format!("/{source}?replication"),
        &[],
        &body,
    )
    .await;
    assert_eq!(
        applied.status, 200,
        "the configuration must be stored, got {} with {:?}",
        applied.status,
        text(&applied)
    );
    applied
}

/// The `<SourceSelectionCriteria>` that opts in to the objects stored under SSE-KMS, and the
/// `<EncryptionConfiguration>` its destination then owes.
fn kms_opt_in(status: &str) -> (String, String) {
    (
        format!(
            "<SourceSelectionCriteria><SseKmsEncryptedObjects><Status>{status}</Status>\
             </SseKmsEncryptedObjects></SourceSelectionCriteria>"
        ),
        format!(
            "<EncryptionConfiguration><ReplicaKmsKeyID>{REPLICA_KEY}</ReplicaKmsKeyID>\
             </EncryptionConfiguration>"
        ),
    )
}

/// One row of the source-selection table: how the object is encrypted, what the rule's
/// criteria say, and whether the destination ends up holding a replica.
struct SelectionCase {
    /// What the row is about, named in every assertion.
    case: &'static str,
    /// The `x-amz-server-side-encryption` the write states, or nothing at all.
    encryption: Option<&'static str>,
    /// The `SseKmsEncryptedObjects` `Status` the rule's criteria name, or no criteria at all.
    opts_in: Option<&'static str>,
    /// Whether the version is replicated.
    replicated: bool,
}

/// RULE: a rule covers an object stored under SSE-KMS only where its
/// `SourceSelectionCriteria` opt in to it; an object stored under any other encryption is
/// covered by the rule's key selection alone.
///
/// The rows differ along what the rule generalises over: WHICH encryption the object is stored
/// under (none stated, SSE-S3, each of the two KMS algorithms) and what the criteria say (no
/// criteria, `Disabled`, `Enabled`).
#[tokio::test]
async fn an_sse_kms_object_is_replicated_only_where_the_rule_opts_in() {
    let rows = [
        SelectionCase {
            case: "no encryption stated, no criteria",
            encryption: None,
            opts_in: None,
            replicated: true,
        },
        SelectionCase {
            case: "SSE-S3, no criteria",
            encryption: Some("AES256"),
            opts_in: None,
            replicated: true,
        },
        SelectionCase {
            case: "SSE-KMS, no criteria",
            encryption: Some("aws:kms"),
            opts_in: None,
            replicated: false,
        },
        SelectionCase {
            case: "dual-layer SSE-KMS, no criteria",
            encryption: Some("aws:kms:dsse"),
            opts_in: None,
            replicated: false,
        },
        SelectionCase {
            case: "SSE-KMS, criteria that do not opt in",
            encryption: Some("aws:kms"),
            opts_in: Some("Disabled"),
            replicated: false,
        },
        SelectionCase {
            case: "SSE-KMS, criteria that opt in",
            encryption: Some("aws:kms"),
            opts_in: Some("Enabled"),
            replicated: true,
        },
        SelectionCase {
            case: "dual-layer SSE-KMS, criteria that opt in",
            encryption: Some("aws:kms:dsse"),
            opts_in: Some("Enabled"),
            replicated: true,
        },
        SelectionCase {
            case: "no encryption stated, criteria that opt in",
            encryption: None,
            opts_in: Some("Enabled"),
            replicated: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = router();
        let source = format!("crr-kms-source-{index}");
        let destination = format!("crr-kms-destination-{index}");
        versioned_bucket(&router, &source).await;
        versioned_bucket(&router, &destination).await;
        let (members, destination_members) = match row.opts_in {
            Some(status) => kms_opt_in(status),
            None => (String::new(), String::new()),
        };
        put_replication(
            &router,
            &source,
            &destination,
            &members,
            &destination_members,
        )
        .await;

        let key = "selected/object.bin";
        let headers: Vec<(&str, &str)> = match row.encryption {
            Some(algorithm) => vec![(ENCRYPTION_HEADER, algorithm)],
            None => Vec::new(),
        };
        let written = put_object(&router, &source, key, b"a version to select", &headers).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the write must be accepted, got {} with {:?}",
            written.status,
            text(&written)
        );

        let replica = get_object(&router, &destination, key, "", &[]).await;
        let expected = if row.replicated { 200 } else { 404 };
        assert_eq!(
            replica.status, expected,
            "case {case:?}: expected the destination read to answer {expected}, got {} with \
             {:?}",
            replica.status,
            text(&replica)
        );
        if row.replicated {
            assert_eq!(
                replica.header(STATUS_HEADER).as_deref(),
                Some(REPLICATION_STATUS_REPLICA),
                "case {case:?}: expected the copy to report {REPLICATION_STATUS_REPLICA:?}, got \
                 {:?}",
                replica.header(STATUS_HEADER)
            );
        }

        // And the SOURCE version says the same thing: a version no rule covers reports no
        // replication status at all, rather than one that is pending or failed.
        let source_read = get_object(&router, &source, key, "", &[]).await;
        assert_eq!(
            source_read.status, 200,
            "case {case:?}: the source version must be readable, got {}",
            source_read.status
        );
        let reported = source_read.header(STATUS_HEADER);
        assert_eq!(
            reported.is_some(),
            row.replicated,
            "case {case:?}: expected the source version to report a replication status: {}, got \
             {reported:?}",
            row.replicated
        );
    }
}

/// `GET /<bucket>/<key>?legal-hold` — `GetObjectLegalHold`.
async fn get_object_legal_hold(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
) -> Answer {
    send_bytes(router, "GET", &format!("/{bucket}/{key}?legal-hold"), &[], b"").await
}

/// RULE: a replica keeps the Object Lock state of its source — the hold a write places and the
/// hold a later call places both reach the copy, in a destination that locks objects.
#[tokio::test]
async fn a_replica_carries_the_object_lock_legal_hold_of_its_source() {
    let router = router();
    let source = "crr-hold-source";
    let destination = "crr-hold-destination";
    lock_enabled_bucket(&router, source).await;
    lock_enabled_bucket(&router, destination).await;
    put_replication(&router, source, destination, "", "").await;

    // Leg 1: the hold the WRITE itself places travels with the copy.
    let held_on_write = "held/on-write.bin";
    let written = put_object(
        &router,
        source,
        held_on_write,
        b"written under a hold",
        &[(LEGAL_HOLD_HEADER, LEGAL_HOLD_ON_STATUS)],
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the write under a hold must be accepted, got {} with {:?}",
        written.status,
        text(&written)
    );
    let on_replica = get_object_legal_hold(&router, destination, held_on_write).await;
    assert_eq!(
        on_replica.status, 200,
        "expected the replica to carry the hold, got {} with {:?}",
        on_replica.status,
        text(&on_replica)
    );
    assert!(
        text(&on_replica).contains(&format!("<Status>{LEGAL_HOLD_ON_STATUS}</Status>")),
        "expected the replica's hold to report {LEGAL_HOLD_ON_STATUS:?}, got {:?}",
        text(&on_replica)
    );

    // Leg 2: a hold placed on the source AFTER the copy was made reaches it too — what a
    // later call changes about a replicated version is replicated like the version itself.
    let held_later = "held/later.bin";
    let written = put_object(&router, source, held_later, b"held after the copy", &[]).await;
    assert_eq!(
        written.status, 200,
        "the write must be accepted, got {} with {:?}",
        written.status,
        text(&written)
    );
    let before = get_object_legal_hold(&router, destination, held_later).await;
    assert_eq!(
        before.status, 404,
        "a version no hold was ever applied to reports none, got {} with {:?}",
        before.status,
        text(&before)
    );
    let applied = put_object_legal_hold(
        &router,
        source,
        held_later,
        "",
        &[],
        &format!("<LegalHold><Status>{LEGAL_HOLD_ON_STATUS}</Status></LegalHold>"),
    )
    .await;
    assert_eq!(
        applied.status, 200,
        "the hold must be applied to the source, got {} with {:?}",
        applied.status,
        text(&applied)
    );
    let after = get_object_legal_hold(&router, destination, held_later).await;
    assert_eq!(
        after.status, 200,
        "expected the hold to reach the replica, got {} with {:?}",
        after.status,
        text(&after)
    );
    assert!(
        text(&after).contains(&format!("<Status>{LEGAL_HOLD_ON_STATUS}</Status>")),
        "expected the replica's hold to report {LEGAL_HOLD_ON_STATUS:?}, got {:?}",
        text(&after)
    );
}

/// RULE: Object Lock state travels only to a destination that locks objects — a bucket
/// carrying no Object Lock configuration could report none.
#[tokio::test]
async fn a_destination_that_locks_nothing_carries_no_hold() {
    let router = router();
    let source = "crr-unlocked-source";
    let destination = "crr-unlocked-destination";
    lock_enabled_bucket(&router, source).await;
    versioned_bucket(&router, destination).await;
    put_replication(&router, source, destination, "", "").await;

    let key = "held/elsewhere.bin";
    let written = put_object(
        &router,
        source,
        key,
        b"written under a hold",
        &[(LEGAL_HOLD_HEADER, LEGAL_HOLD_ON_STATUS)],
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the write under a hold must be accepted, got {} with {:?}",
        written.status,
        text(&written)
    );
    let replica = get_object(&router, destination, key, "", &[]).await;
    assert_eq!(
        replica.status, 200,
        "the version must still be replicated, got {} with {:?}",
        replica.status,
        text(&replica)
    );
    let hold = get_object_legal_hold(&router, destination, key).await;
    assert_eq!(
        hold.status, 400,
        "a bucket that locks nothing serves no Object Lock call, got {} with {:?}",
        hold.status,
        text(&hold)
    );
}

/// The grants a read of an ACL reports, so the two halves of a replication can be compared
/// against each other rather than against a hand-spelled expectation.
async fn acl_grants(router: &MultiServiceRouter, bucket: &str, key: &str) -> Vec<ReportedGrant> {
    let read = get_object_acl(router, bucket, key, "", &[]).await;
    assert_eq!(
        read.status, 200,
        "the ACL of {bucket}/{key} must be readable, got {} with {:?}",
        read.status,
        text(&read)
    );
    reported_grants(&read)
}

/// RULE: an ACL set on the SOURCE of a replication reaches its replica, and an ACL set on the
/// REPLICA stays there — a replica is not itself replicated.
#[tokio::test]
async fn a_source_acl_reaches_the_replica_while_a_replica_acl_stays_put() {
    let router = router();
    let source = "crr-acl-source";
    let destination = "crr-acl-destination";
    versioned_bucket(&router, source).await;
    versioned_bucket(&router, destination).await;
    // An ACL is set only on a bucket whose Object Ownership admits one: with the bucket owner
    // ENFORCED "ACLs are disabled and no longer affect permissions" (`PutObjectAcl`'s own
    // documentation), which is the setting a bucket is created with.
    for bucket in [source, destination] {
        let owned = put_ownership_controls(&router, bucket, &["ObjectWriter"]).await;
        assert_eq!(
            owned.status, 200,
            "the bucket {bucket:?} must admit ACLs, got {} with {:?}",
            owned.status,
            text(&owned)
        );
    }
    put_replication(&router, source, destination, "", "").await;

    let key = "acl/subject.bin";
    let written = put_object(&router, source, key, b"an acl subject", &[]).await;
    assert_eq!(
        written.status, 200,
        "the write must be accepted, got {} with {:?}",
        written.status,
        text(&written)
    );
    assert_eq!(
        acl_grants(&router, destination, key).await,
        acl_grants(&router, source, key).await,
        "the replica must start from the ACL its source carries"
    );

    // A grant to another account, which is not a public ACL and so is not held back by Block
    // Public Access: what is under test is that the CHANGE is replicated.
    let grantee = "79a59df900b949e55d96a1e698fbacedfd6e09d98eacf8f8d5218e7cd47ef2be";
    let granted = put_object_acl(
        &router,
        source,
        key,
        "",
        &[("x-amz-grant-read", &format!("id=\"{grantee}\""))],
        "",
    )
    .await;
    assert_eq!(
        granted.status, 200,
        "the ACL must be set on the source, got {} with {:?}",
        granted.status,
        text(&granted)
    );
    let source_grants = acl_grants(&router, source, key).await;
    assert!(
        source_grants.contains(&user_grant(grantee, PERMISSION_READ)),
        "the source must carry the grant that was set, got {source_grants:?}"
    );
    assert_eq!(
        acl_grants(&router, destination, key).await,
        source_grants,
        "expected the source's ACL update to reach the replica"
    );

    // And the other way: an ACL set DIRECTLY on the replica is not replicated back.
    let other = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let on_replica = put_object_acl(
        &router,
        destination,
        key,
        "",
        &[("x-amz-grant-read", &format!("id=\"{other}\""))],
        "",
    )
    .await;
    assert_eq!(
        on_replica.status, 200,
        "the ACL must be set on the replica, got {} with {:?}",
        on_replica.status,
        text(&on_replica)
    );
    let after = acl_grants(&router, source, key).await;
    assert_eq!(
        after, source_grants,
        "expected the replica's own ACL not to be replicated back, got {after:?}"
    );
}

/// RULE: the tag set a later call places on a replicated version reaches its replica, like
/// every other part of the metadata replication keeps in step.
#[tokio::test]
async fn a_source_tag_set_reaches_the_replica() {
    let router = router();
    let source = "crr-tags-source";
    let destination = "crr-tags-destination";
    versioned_bucket(&router, source).await;
    versioned_bucket(&router, destination).await;
    put_replication(&router, source, destination, "", "").await;

    let key = "tags/subject.bin";
    let written = put_object(&router, source, key, b"a tag subject", &[]).await;
    assert_eq!(
        written.status, 200,
        "the write must be accepted, got {} with {:?}",
        written.status,
        text(&written)
    );

    let tags = [("stage".to_string(), "live".to_string())];
    let tagged = put_object_tagging(&router, source, key, &tags).await;
    assert_eq!(
        tagged.status, 200,
        "the tag set must be stored on the source, got {} with {:?}",
        tagged.status,
        text(&tagged)
    );
    let on_replica = get_object_tagging(&router, destination, key, "").await;
    assert_eq!(
        on_replica.status, 200,
        "the replica's tag set must be readable, got {} with {:?}",
        on_replica.status,
        text(&on_replica)
    );
    let body = text(&on_replica);
    for member in ["<Key>stage</Key>", "<Value>live</Value>"] {
        assert!(
            body.contains(member),
            "expected the replica's tag set to carry {member:?}, got {body:?}"
        );
    }

    // And the removal reaches it too: what the source carries is what the replica carries.
    let untagged = send(
        &router,
        "DELETE",
        &format!("/{source}/{key}?tagging"),
        &[],
        "",
    )
    .await;
    assert_eq!(
        untagged.status, 204,
        "the removal must be accepted, got {} with {:?}",
        untagged.status,
        text(&untagged)
    );
    let after = get_object_tagging(&router, destination, key, "").await;
    assert_eq!(
        after.status, 200,
        "the replica's tag set must still be readable, got {} with {:?}",
        after.status,
        text(&after)
    );
    assert!(
        !text(&after).contains("<Key>stage</Key>"),
        "expected the removal to reach the replica, got {:?}",
        text(&after)
    );
}

/// RULE: a rule of the EARLIER schema replicates the delete markers a caller's delete lays; a
/// rule of the later schema replicates them only where its `DeleteMarkerReplication` asks for
/// it.
///
/// The rows differ along which schema the rule is written in and what it says about delete
/// markers: the earlier schema's bare `Prefix` with no such element, and the later schema's
/// `Filter` with each of the two statuses that element publishes.
#[tokio::test]
async fn the_earlier_schema_replicates_the_delete_markers_a_caller_lays() {
    // (case, the members the rule carries beside its Status, whether the marker is replicated)
    let rows: [(&str, &str, bool); 4] = [
        (
            "a rule of the earlier schema, scoped by a bare Prefix",
            "<Prefix>marked/</Prefix>",
            true,
        ),
        (
            "a rule of the earlier schema covering the whole bucket",
            "<Prefix></Prefix>",
            true,
        ),
        (
            "a rule of the later schema whose delete markers stay where they are",
            "<Priority>1</Priority><Filter><Prefix>marked/</Prefix></Filter>\
             <DeleteMarkerReplication><Status>Disabled</Status></DeleteMarkerReplication>",
            false,
        ),
        (
            "a rule of the later schema asking for its delete markers",
            "<Priority>1</Priority><Filter><Prefix>marked/</Prefix></Filter>\
             <DeleteMarkerReplication><Status>Enabled</Status></DeleteMarkerReplication>",
            true,
        ),
    ];

    for (index, (case, members, replicated)) in rows.iter().enumerate() {
        let router = router();
        let source = format!("crr-marker-schema-source-{index}");
        let destination = format!("crr-marker-schema-destination-{index}");
        versioned_bucket(&router, &source).await;
        versioned_bucket(&router, &destination).await;
        put_replication(&router, &source, &destination, members, "").await;

        let key = "marked/object.bin";
        let written = put_object(&router, &source, key, b"a version to hide", &[]).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: the write must be accepted, got {} with {:?}",
            written.status,
            text(&written)
        );
        let replica = get_object(&router, &destination, key, "", &[]).await;
        assert_eq!(
            replica.status, 200,
            "case {case:?}: the version itself must be replicated first, got {} with {:?}",
            replica.status,
            text(&replica)
        );

        let deleted = send(&router, "DELETE", &format!("/{source}/{key}"), &[], "").await;
        assert_eq!(
            deleted.status, 204,
            "case {case:?}: the delete must answer 204, got {} with {:?}",
            deleted.status,
            text(&deleted)
        );
        let after = get_object(&router, &destination, key, "", &[]).await;
        let expected = if *replicated { 404 } else { 200 };
        assert_eq!(
            after.status, expected,
            "case {case:?}: expected the destination read to answer {expected} after the \
             delete, got {} with {:?}",
            after.status,
            text(&after)
        );
    }
}
