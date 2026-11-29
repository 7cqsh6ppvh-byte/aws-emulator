// SPDX-License-Identifier: CC0-1.0

//! What a CREATE that states both an ACL and the Object Ownership setting that DISABLES ACLs
//! is answered, in each of the two spellings an ACL arrives in.
//!
//! RULE under test: under `BucketOwnerEnforced` "ACLs are disabled and no longer affect
//! permissions" (`PutBucketAcl`'s own documentation), so a bucket cannot come into being
//! holding both that setting and an ACL granting more than its owner's own control: the
//! create that states the pair is refused `InvalidBucketAclWithObjectOwnership`, and a put
//! against a bucket already in that posture is `AccessControlListNotSupported`. The refusal
//! is about the ACL and the setting, NOT about the FORM the ACL arrived in — a canned ACL and
//! the explicit `x-amz-grant-*` headers that stand for the same grants are answered alike —
//! and not about which canned ACL it is, since `BucketOwnerEnforced` is the setting a bucket
//! carries when a create states none.
//!
//! Where [`super::bucket_canned_acl_set`] owns WHICH canned ACLs a bucket accepts and what
//! each stands for, and [`super::bucket_acl`] owns the ACL document, this suite spans the
//! pairing: the rows differ along the SPELLING (canned and explicit-grant), along whether the
//! create states the enforced setting or leaves it to the default, and along the ACL itself
//! (the published bucket row that grants the `LogDelivery` group its write access, and a
//! public canned ACL) — and the admitted side is driven too, so what the rows show is the
//! pairing rather than the request.
//!
//! Every call goes over the wire through the harness the other bucket suites own.

use service_com_amazonaws_s3_amazons3::state::{
    canonical_user_id, LOG_DELIVERY_GROUP_URI, PERMISSION_FULL_CONTROL, PERMISSION_READ_ACP,
    PERMISSION_WRITE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_acl::{group_grant, put_acl, reported_grants, user_grant};
use super::bucket_lifecycle::{create_bucket, router, send, Answer};
use super::bucket_ownership_controls::put_ownership_controls;
use super::bucket_public_access_block::allow_public_access;

/// The Object Ownership setting under which ACLs affect permissions.
const ACLS_ENABLED: &str = "ObjectWriter";

/// The setting a bucket carries when a create states none, under which ACLs are disabled.
const ACLS_DISABLED: &str = "BucketOwnerEnforced";

/// The code a CREATE answers an ACL stated beside the setting that disables ACLs with.
const ACL_WITH_OWNERSHIP: &str = "InvalidBucketAclWithObjectOwnership";

/// The code a PUT against a bucket already in that posture answers.
const ACLS_NOT_SUPPORTED: &str = "AccessControlListNotSupported";

/// `GET /<bucket>?acl` — `GetBucketAcl`.
async fn get_acl(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?acl"), &[], "").await
}

/// One spelling an ACL arrives in: how the case is named, and the header pair that carries it.
struct Spelling {
    case: &'static str,
    header: &'static str,
    value: String,
}

/// The two spellings of the ACL that grants the `LogDelivery` group its write access, and one
/// public canned ACL beside them, so the rows are not about one value.
fn spellings() -> Vec<Spelling> {
    vec![
        Spelling {
            case: "the canned spelling of the LogDelivery grants",
            header: "x-amz-acl",
            value: "log-delivery-write".to_string(),
        },
        Spelling {
            case: "the explicit-grant spelling of the same grants",
            header: "x-amz-grant-write",
            value: format!("uri={LOG_DELIVERY_GROUP_URI}"),
        },
        Spelling {
            case: "a public canned ACL",
            header: "x-amz-acl",
            value: "public-read".to_string(),
        },
    ]
}

/// RULE: a create that states an ACL and the enforced setting together is refused
/// `InvalidBucketAclWithObjectOwnership` — whichever spelling the ACL arrived in, and whether
/// the create named the setting or left it to the default.
#[tokio::test]
async fn a_create_stating_both_an_acl_and_the_enforced_setting_is_refused() {
    let router = router();

    for (index, spelling) in spellings().into_iter().enumerate() {
        for (slug, ownership) in [("named", Some(ACLS_DISABLED)), ("default", None)] {
            let bucket = format!("acl-with-ownership-{index}-{slug}");
            let mut headers = vec![(spelling.header, spelling.value.as_str())];
            if let Some(ownership) = ownership {
                headers.push(("x-amz-object-ownership", ownership));
            }
            let refused = send(&router, "PUT", &format!("/{bucket}"), &headers, "").await;
            assert_eq!(
                (refused.status, refused.error_code()),
                (400, ACL_WITH_OWNERSHIP.to_string()),
                "case {} with the setting {slug}: expected {ACL_WITH_OWNERSHIP}, got {} with \
                 body {:?}",
                spelling.case,
                refused.status,
                String::from_utf8_lossy(&refused.body)
            );

            // Nothing was created: the bucket the refused create named holds no ACL to read.
            let read = get_acl(&router, &bucket).await;
            assert_eq!(
                read.error_code(),
                "NoSuchBucket",
                "case {} with the setting {slug}: a refused create must leave no bucket, got \
                 {} with body {:?}",
                spelling.case,
                read.status,
                String::from_utf8_lossy(&read.body)
            );
        }
    }
}

/// RULE, the other half: the same ACL stated beside the setting that ENABLES ACLs is served,
/// and the bucket holds the grants the ACL names — so the refusals above are about the pairing
/// and not about the ACL or its spelling.
#[tokio::test]
async fn a_create_stating_the_enabling_setting_holds_the_acl_it_states() {
    let router = router();
    let owner = canonical_user_id();
    let bucket = "acl-with-ownership-served";

    let created = send(
        &router,
        "PUT",
        &format!("/{bucket}"),
        &[
            ("x-amz-acl", "log-delivery-write"),
            ("x-amz-object-ownership", ACLS_ENABLED),
        ],
        "",
    )
    .await;
    assert_eq!(
        created.status, 200,
        "expected the create stating the enabling setting to be served, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    assert_eq!(
        reported_grants(&get_acl(&router, bucket).await),
        vec![
            user_grant(&owner, PERMISSION_FULL_CONTROL),
            group_grant(LOG_DELIVERY_GROUP_URI, PERMISSION_WRITE),
            group_grant(LOG_DELIVERY_GROUP_URI, PERMISSION_READ_ACP),
        ],
        "expected the bucket to hold the grants that canned ACL's own row states"
    );
}

/// RULE: a PUT against a bucket already in the enforced posture is the bucket's refusal,
/// `AccessControlListNotSupported`, in either spelling — and the same put is served once the
/// bucket is switched to the setting that enables ACLs.
#[tokio::test]
async fn a_put_against_a_bucket_whose_acls_are_disabled_is_refused_in_either_spelling() {
    let router = router();

    for (index, spelling) in spellings().into_iter().enumerate() {
        let bucket = format!("acl-disabled-put-{index}");
        let created = create_bucket(&router, &bucket, None, None).await;
        assert_eq!(
            created.status, 200,
            "case {}: the bucket must be created, got {}",
            spelling.case, created.status
        );
        // A bucket is created with every Block Public Access switch on, which would deny the
        // public row for a different reason than the one under test.
        allow_public_access(&router, &bucket).await;

        let refused = put_acl(
            &router,
            &bucket,
            &[(spelling.header, spelling.value.as_str())],
            "",
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_code()),
            (400, ACLS_NOT_SUPPORTED.to_string()),
            "case {}: expected {ACLS_NOT_SUPPORTED}, got {} with body {:?}",
            spelling.case,
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );

        // And the same put is served once the bucket allows ACLs at all: the refusal was the
        // bucket's posture rather than the ACL.
        let enabled = put_ownership_controls(&router, &bucket, &[ACLS_ENABLED]).await;
        assert_eq!(
            enabled.status, 200,
            "case {}: the bucket must take the setting that enables ACLs, got {}",
            spelling.case, enabled.status
        );
        let served = put_acl(
            &router,
            &bucket,
            &[(spelling.header, spelling.value.as_str())],
            "",
        )
        .await;
        assert_eq!(
            served.status, 200,
            "case {}: expected the same put to be served once ACLs are enabled, got {} with \
             body {:?}",
            spelling.case,
            served.status,
            String::from_utf8_lossy(&served.body)
        );
    }
}
