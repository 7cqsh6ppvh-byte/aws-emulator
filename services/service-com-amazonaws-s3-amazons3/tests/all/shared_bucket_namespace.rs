// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the names Amazon S3's SHARED bucket namespace already holds outside
//! this account.
//!
//! The rule under test: "general purpose buckets exist in a global namespace, which means
//! that each bucket name must be unique across all Amazon Web Services accounts in all the
//! Amazon Web Services Regions within a partition" (`CreateBucket`'s own documentation). So a
//! name another account holds is not available to this one, however the request asks for it:
//! the create is refused `BucketAlreadyExists` (409) — the error for a name another owner
//! holds — rather than answered as a bucket the caller already owns, and nothing is written.
//! Every other name is the account's to create, which is what tells the two apart.
//!
//! The catalog ([`BUCKETS_HELD_OUTSIDE_THE_ACCOUNT`]) is walked, so a name added to it is
//! covered here without a row being written for it, and the rows differ along what a request
//! can vary while the name stays the same: the Region its location constraint asks for, the
//! namespace it declares, and whether the account already holds a bucket of its own.

use service_com_amazonaws_s3_amazons3::state::shared_namespace::BUCKETS_HELD_OUTSIDE_THE_ACCOUNT;

use super::bucket_lifecycle::{create_bucket, router};
use super::list_buckets::list_buckets;
use super::object_and_tagging_roundtrip::text;

/// RULE: a name the shared namespace holds outside this account is refused to every create,
/// whatever Region or namespace the request asks for, and leaves the account's own buckets
/// exactly as they were.
#[tokio::test]
async fn a_name_held_outside_the_account_is_not_this_accounts_to_create() {
    let router = router();
    // A bucket of the account's own, so the refusals below are seen not to disturb it.
    let held = "a-bucket-of-the-callers-own";
    let created = create_bucket(&router, held, None, None).await;
    assert!(
        (200..300).contains(&created.status),
        "setup: the account's own bucket must be created, got {} with {:?}",
        created.status,
        text(&created)
    );

    // What a request may vary while naming the same bucket: the Region its location
    // constraint asks for (none, the default one, another one) and the namespace it declares.
    let variations: [(&str, Option<&str>, Option<&str>); 4] = [
        // No constraint means the default Region; the other two are a constraint naming
        // another Region and the legacy spelling of one.
        ("no location constraint", None, None),
        ("another Region", Some("us-west-2"), None),
        ("the legacy EU constraint", Some("EU"), None),
        (
            "the shared global namespace declared",
            None,
            Some("global"),
        ),
    ];

    for name in BUCKETS_HELD_OUTSIDE_THE_ACCOUNT {
        for (variation, constraint, namespace) in &variations {
            let case = format!("{name} with {variation}");
            let answer = create_bucket(&router, name, *constraint, *namespace).await;
            assert_eq!(
                answer.status,
                409,
                "case {case:?}: creating a name held outside the account must be refused with \
                 409, got {} and body {:?}",
                answer.status,
                text(&answer)
            );
            assert_eq!(
                answer.error_code(),
                "BucketAlreadyExists",
                "case {case:?}: expected the name-not-available code, got {:?}",
                answer.error_code()
            );
        }

        let listing = text(&list_buckets(&router, "").await);
        assert!(
            !listing.contains(&format!("<Name>{name}</Name>")),
            "case {name:?}: a refused create must leave the name out of the account's own \
             buckets, got {listing}"
        );
    }

    let listing = text(&list_buckets(&router, "").await);
    assert!(
        listing.contains(&format!("<Name>{held}</Name>")),
        "the account's own bucket must still be listed, got {listing}"
    );
}

/// RULE, the other half: the namespace is keyed by the WHOLE name, so a name the catalog does
/// not carry is the account's to create — including the near-misses of a catalogued one.
#[tokio::test]
async fn a_name_the_catalog_does_not_carry_is_still_the_accounts_to_create() {
    let router = router();
    let first = BUCKETS_HELD_OUTSIDE_THE_ACCOUNT
        .first()
        .expect("the catalog carries at least one name");

    // Each row differs along a way a name can be close to a catalogued one and still be
    // another name: a suffix, a prefix, a character short, another separator.
    for (case, name) in [
        ("a catalogued name with a suffix", format!("{first}-copy")),
        ("a catalogued name with a prefix", format!("my-{first}")),
        (
            "a catalogued name one character short",
            first[..first.len() - 1].to_string(),
        ),
        (
            "a catalogued name with another separator",
            first.replace('-', "."),
        ),
    ] {
        let answer = create_bucket(&router, &name, None, None).await;
        assert!(
            (200..300).contains(&answer.status),
            "case {case:?}: {name:?} is the account's to create, got {} with {:?}",
            answer.status,
            text(&answer)
        );
        let listing = text(&list_buckets(&router, "").await);
        assert!(
            listing.contains(&format!("<Name>{name}</Name>")),
            "case {case:?}: the created bucket {name:?} must be listed, got {listing}"
        );
    }
}
