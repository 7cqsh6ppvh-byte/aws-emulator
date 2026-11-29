// SPDX-License-Identifier: CC0-1.0

//! WHICH canned ACLs a BUCKET accepts on `x-amz-acl`, and what each of them stands for.
//!
//! RULE under test: the canned ACLs Amazon S3 accepts for a bucket are the BUCKET rows of
//! the published canned ACL table — "Amazon S3 supports a set of predefined ACLs, known as
//! canned ACLs. Each canned ACL has a predefined set of grantees and permissions. Specify
//! the canned ACL name as the value of x-amz-acl" (`PutBucketAcl`'s own documentation) —
//! which is the four values `BucketCannedACL` publishes
//! (`smithy_query(query="shape",shape="BucketCannedACL")`) AND `log-delivery-write`, the row
//! that table applies to a bucket and the enum omits: "log-delivery-write — Applies to:
//! Bucket — The LogDelivery group gets WRITE and READ_ACP permissions on the bucket" (Amazon
//! S3 User Guide, *Canned ACL*). Each accepted value expands into exactly the grants its row
//! documents, which `GetBucketAcl` reads back; a value outside the set is `InvalidArgument`;
//! and on a bucket whose Object Ownership setting disables ACLs every one of them is
//! `AccessControlListNotSupported` instead, because that refusal is about the bucket and not
//! about the value.
//!
//! The rows span what the rule generalises over: WHICH canned ACL (all five, each with the
//! grantees and permissions its row names — a row the issue did not cite, `authenticated-read`,
//! included), WHICH operation names it (the `PutBucketAcl` subresource and the `CreateBucket`
//! that sets the bucket's first ACL), and HOW a value misses the set (a row of the OBJECT
//! half of the table, a value no row names, an accepted value in another case).
//!
//! Every call goes over the wire through the harness the other bucket suites own, so what is
//! pinned is the wire document; the ACL document reader is `bucket_acl`'s, because that is
//! the suite that owns the `AccessControlPolicy` parser.

use service_com_amazonaws_s3_amazons3::state::{
    canonical_user_id, ALL_USERS_GROUP_URI, AUTHENTICATED_USERS_GROUP_URI, LOG_DELIVERY_GROUP_URI,
    PERMISSION_FULL_CONTROL, PERMISSION_READ, PERMISSION_READ_ACP, PERMISSION_WRITE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_acl::{group_grant, put_acl, reported_grants, user_grant, ReportedGrant};
use super::bucket_lifecycle::{create_bucket, router, send, Answer};
use super::bucket_ownership_controls::put_ownership_controls;
use super::bucket_public_access_block::allow_public_access;

/// The canned ACL the published table applies to a BUCKET and `BucketCannedACL` omits.
const LOG_DELIVERY_WRITE: &str = "log-delivery-write";

/// The code and status S3 answers an `x-amz-acl` value it does not accept with.
const INVALID_ARGUMENT: &str = "InvalidArgument";
/// See [`INVALID_ARGUMENT`].
const REFUSAL_STATUS: u16 = 400;

/// The code S3 answers an ACL write on a bucket whose Object Ownership setting disables ACLs
/// with, and the sentence its error-responses list carries for it: "AccessControlListNotSupported
/// - The bucket does not allow ACLs".
const ACL_NOT_SUPPORTED: &str = "AccessControlListNotSupported";
/// See [`ACL_NOT_SUPPORTED`].
const ACL_NOT_SUPPORTED_MESSAGE: &str = "The bucket does not allow ACLs";

/// `GET /<bucket>?acl` — `GetBucketAcl`.
async fn get_acl(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?acl"), &[], "").await
}

/// `PUT /<bucket>` — `CreateBucket` carrying the canned ACL and the ownership setting the
/// case names, which is the other operation a bucket's canned ACL arrives on.
async fn create_bucket_with_acl(
    router: &MultiServiceRouter,
    bucket: &str,
    canned: &str,
) -> Answer {
    send(
        router,
        "PUT",
        &format!("/{bucket}"),
        &[
            ("x-amz-object-ownership", "ObjectWriter"),
            ("x-amz-acl", canned),
        ],
        "",
    )
    .await
}

/// A bucket whose ACLs affect permissions and whose Block Public Access switches block
/// nothing, so what a canned ACL expands to is what is observed rather than a guardrail.
async fn bucket_with_acls_enabled(router: &MultiServiceRouter, bucket: &str) {
    let created = create_bucket(router, bucket, None, None).await;
    assert_eq!(
        created.status, 200,
        "the bucket {bucket:?} must be created first, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let enabled = put_ownership_controls(router, bucket, &["ObjectWriter"]).await;
    assert_eq!(
        enabled.status, 200,
        "the bucket {bucket:?} must take the ownership setting that enables ACLs, got {} with \
         body {:?}",
        enabled.status,
        String::from_utf8_lossy(&enabled.body)
    );
    allow_public_access(router, bucket).await;
}

/// One row: the canned ACL, and the grants the published table says it stands for — the
/// owner's `FULL_CONTROL` first, then the row's own grantees.
fn canned_rows() -> Vec<(&'static str, Vec<ReportedGrant>)> {
    let owner = canonical_user_id();
    vec![
        (
            "private",
            vec![user_grant(&owner, PERMISSION_FULL_CONTROL)],
        ),
        (
            "public-read",
            vec![
                user_grant(&owner, PERMISSION_FULL_CONTROL),
                group_grant(ALL_USERS_GROUP_URI, PERMISSION_READ),
            ],
        ),
        (
            "public-read-write",
            vec![
                user_grant(&owner, PERMISSION_FULL_CONTROL),
                group_grant(ALL_USERS_GROUP_URI, PERMISSION_READ),
                group_grant(ALL_USERS_GROUP_URI, PERMISSION_WRITE),
            ],
        ),
        (
            "authenticated-read",
            vec![
                user_grant(&owner, PERMISSION_FULL_CONTROL),
                group_grant(AUTHENTICATED_USERS_GROUP_URI, PERMISSION_READ),
            ],
        ),
        (
            LOG_DELIVERY_WRITE,
            vec![
                user_grant(&owner, PERMISSION_FULL_CONTROL),
                group_grant(LOG_DELIVERY_GROUP_URI, PERMISSION_WRITE),
                group_grant(LOG_DELIVERY_GROUP_URI, PERMISSION_READ_ACP),
            ],
        ),
    ]
}

/// RULE: every canned ACL of the bucket half of the table is accepted by `PutBucketAcl` and
/// becomes exactly the grants its row documents, read back through `GetBucketAcl`.
#[tokio::test]
async fn every_bucket_canned_acl_is_accepted_and_expands_to_its_documented_grants() {
    let router = router();

    for (index, (canned, expected)) in canned_rows().into_iter().enumerate() {
        let bucket = format!("canned-acl-set-{index}");
        bucket_with_acls_enabled(&router, &bucket).await;

        let put = put_acl(&router, &bucket, &[("x-amz-acl", canned)], "").await;
        assert_eq!(
            put.status,
            200,
            "case {canned:?}: a canned ACL a bucket accepts must be served, got {} with body \
             {:?}",
            put.status,
            String::from_utf8_lossy(&put.body)
        );
        assert!(
            put.body.is_empty(),
            "case {canned:?}: the write answers an empty body, got {:?}",
            String::from_utf8_lossy(&put.body)
        );

        let read = get_acl(&router, &bucket).await;
        assert_eq!(
            read.status,
            200,
            "case {canned:?}: the ACL must read back, got {} with body {:?}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        let grants = reported_grants(&read);
        assert_eq!(
            grants, expected,
            "case {canned:?}: expected the grants its row documents, got {grants:?}"
        );
    }
}

/// RULE, on the other operation that names one: the canned ACL a `CreateBucket` carries is
/// the bucket's first ACL, expanded the same way.
#[tokio::test]
async fn the_canned_acl_a_create_names_is_the_buckets_first_acl() {
    let router = router();

    for (index, (canned, expected)) in canned_rows().into_iter().enumerate() {
        let bucket = format!("canned-acl-create-{index}");
        let created = create_bucket_with_acl(&router, &bucket, canned).await;
        assert_eq!(
            created.status,
            200,
            "case {canned:?}: the create naming it must be served, got {} with body {:?}",
            created.status,
            String::from_utf8_lossy(&created.body)
        );
        // A bucket is created with all four Block Public Access switches on, and
        // `IgnorePublicAcls` DROPS a public grant from an ACL report — so the switches are
        // lifted before the read, exactly as the other ACL suites lift them, and what is
        // observed is the ACL the create stored.
        allow_public_access(&router, &bucket).await;

        let grants = reported_grants(&get_acl(&router, &bucket).await);
        assert_eq!(
            grants, expected,
            "case {canned:?}: the created bucket must report the grants its row documents, got \
             {grants:?}"
        );
    }
}

/// RULE: a value outside the set is `InvalidArgument`, and the bucket keeps the ACL it had.
#[tokio::test]
async fn a_value_outside_the_bucket_canned_acls_is_refused() {
    let router = router();
    let bucket = "canned-acl-outside";
    bucket_with_acls_enabled(&router, bucket).await;
    let stored = reported_grants(&get_acl(&router, bucket).await);

    // The rows differ along HOW a value misses the set: a row of the OBJECT half of the
    // table, another value whose name starts the same way as the bucket row this suite is
    // about, an accepted value in another case, and a prefix of an accepted one.
    for canned in [
        "bucket-owner-full-control",
        "log-delivery-read",
        "LOG-DELIVERY-WRITE",
        "log-delivery",
    ] {
        let refused = put_acl(&router, bucket, &[("x-amz-acl", canned)], "").await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (REFUSAL_STATUS, INVALID_ARGUMENT.to_string()),
            "case {canned:?}: a value outside the set must be refused, got {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            reported_grants(&get_acl(&router, bucket).await),
            stored,
            "case {canned:?}: a refused write must leave the stored ACL untouched"
        );
    }
}

/// RULE: on a bucket whose Object Ownership setting disables ACLs, the refusal is about the
/// BUCKET — `AccessControlListNotSupported` for every value the set accepts, the bucket-only
/// row included, because the value was never the fault.
#[tokio::test]
async fn a_bucket_that_does_not_allow_acls_refuses_every_canned_acl_the_same_way() {
    let router = router();
    let bucket = "canned-acl-disabled";
    // A bucket created with no ownership header: "by default, `ObjectOwnership` is set to
    // `BucketOwnerEnforced` and ACLs are disabled"
    // (`smithy_query(query="shape",shape="ObjectOwnership")`).
    let created = create_bucket(&router, bucket, None, None).await;
    assert_eq!(
        created.status, 200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    // The Block Public Access switches are lifted and only the ownership setting left in
    // force, so what refuses each write is the bucket's ACL posture: a PUBLIC ACL is denied
    // for being public before the posture is read at all, which is that guardrail's rule and
    // not this one.
    allow_public_access(&router, bucket).await;

    for (canned, _) in canned_rows() {
        let refused = put_acl(&router, bucket, &[("x-amz-acl", canned)], "").await;
        assert_eq!(
            (
                refused.status,
                refused.error_code(),
                refused.error_message()
            ),
            (
                REFUSAL_STATUS,
                ACL_NOT_SUPPORTED.to_string(),
                ACL_NOT_SUPPORTED_MESSAGE.to_string()
            ),
            "case {canned:?}: a bucket that does not allow ACLs refuses the write for being \
             that bucket, got {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
    }
}
