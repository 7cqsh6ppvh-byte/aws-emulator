// SPDX-License-Identifier: CC0-1.0

//! The blocked encryption types a general purpose bucket reports, WHEREVER the bucket resides
//! and whichever endpoint the call reached.
//!
//! RULE: `BlockedEncryptionTypes` is "a bucket-level setting for Amazon S3 general purpose
//! buckets used to prevent the upload of new objects encrypted with the specified server-side
//! encryption type"
//! (`smithy_query(query="doc",shape="ServerSideEncryptionRule",member="BlockedEncryptionTypes")`)
//! — a setting of the BUCKET, so every rule `GetBucketEncryption` reports for a general purpose
//! bucket carries the set in force on it: the one the configuration named, or the customer-key
//! type the bucket carries of its own where it named none. Where the bucket was placed is no
//! part of that setting: `CreateBucketConfiguration$LocationConstraint` "specifies the Region
//! where the bucket will be created", and the Region a bucket resides in decides neither which
//! encryption types it blocks nor whether the member is reported at all.
//!
//! The rows differ along what the rule generalises over: the `LocationConstraint` the create
//! named — none at all, a Region code, the legacy aggregate value, and Regions in other
//! partitions — crossed with HOW the bucket came by the configuration in force (nothing
//! configured, an algorithm alone, an algorithm with the Bucket Key on, an SSE-KMS algorithm in
//! each key-reference form the model documents, a configuration that names a blocked set of its
//! own, and a configuration withdrawn by a reset). Each row's calls are addressed to the
//! endpoint of the bucket's OWN Region, the way a client that placed it there reaches it.
//!
//! Every assertion drives a real HTTP request through the router (the harness and the payload
//! writer the bucket-lifecycle and bucket-encryption suites in this crate own), so what is
//! pinned is the wire behaviour rather than any handler's internals.

use service_com_amazonaws_s3_amazons3::state::{
    default_blocked_encryption_types, DEFAULT_SSE_ALGORITHM,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{
    as_reported, configuration_payload, default_rule, reported_rules, Rule,
    ENCRYPTION_TYPE_VALUES,
};
use super::bucket_lifecycle::{constraint_region, create_bucket, router, send_in_region, Answer};
use super::object_and_tagging_roundtrip::text;

/// The element a reported rule carries its blocked set in — the member's own name, the model
/// putting no `xmlName` on it.
const BLOCKED_ELEMENT: &str = "BlockedEncryptionTypes";

/// The two published `EncryptionType` values, from the model-derived list the encryption suite
/// owns (`[NONE, SSE-C]`): the first blocks no upload at all, the second names server-side
/// encryption with customer-provided keys.
const PERMITTED_TYPE: &str = ENCRYPTION_TYPE_VALUES[0];
const CUSTOMER_KEY_TYPE: &str = ENCRYPTION_TYPE_VALUES[1];

/// The `LocationConstraint` values the rows place their buckets with, from the published
/// catalog (`smithy_query(query="shape",shape="BucketLocationConstraint")`), plus the
/// unspecified constraint that stands for `us-east-1`.
///
/// Three of them — the legacy aggregate value, and the Regions of the China and GovCloud
/// partitions — are entries this issue never cited: where a bucket resides is what the rule
/// generalises over, so a Region nothing recorded behaves like any other.
const LOCATIONS: [(&str, Option<&str>); 5] = [
    ("no constraint at all", None),
    ("a named Region", Some("us-west-2")),
    ("the legacy aggregate constraint", Some("EU")),
    ("a Region of another partition", Some("cn-north-1")),
    ("a Region of the GovCloud partition", Some("us-gov-west-1")),
];

/// A KMS key in each form `KMSMasterKeyID` documents ("you can specify the key ID, key alias,
/// or the Amazon Resource Name (ARN) of the KMS key"), and S3 "doesn't validate the KMS key ID
/// provided in PutBucketEncryption requests" (`PutBucketEncryption`'s own documentation), so a
/// reference no key answers to is a configuration like any other.
const KEY_ID: &str = "1234abcd-12ab-34cd-56ef-1234567890ab";
const KEY_ARN: &str = "arn:aws:kms:us-west-2:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab";
const KEY_ALIAS: &str = "alias/blocked-types-cmk";

/// One configuration form a row stands its bucket up with: what the row is called, the rules it
/// puts (none at all for a bucket nothing configured), and whether a reset withdraws them again.
struct Configuration {
    case: &'static str,
    rules: Vec<Rule>,
    reset: bool,
}

/// The configuration forms every location is crossed with.
fn configurations() -> Vec<Configuration> {
    vec![
        Configuration {
            case: "nothing configured",
            rules: Vec::new(),
            reset: false,
        },
        Configuration {
            case: "the SSE-S3 algorithm alone",
            rules: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)],
            reset: false,
        },
        Configuration {
            case: "the algorithm with the Bucket Key on",
            rules: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM).with_bucket_key(true)],
            reset: false,
        },
        Configuration {
            case: "an SSE-KMS algorithm naming a bare key id",
            rules: vec![Rule::by_default("aws:kms").with_key(KEY_ID)],
            reset: false,
        },
        Configuration {
            case: "an SSE-KMS algorithm naming a key ARN",
            rules: vec![Rule::by_default("aws:kms").with_key(KEY_ARN)],
            reset: false,
        },
        Configuration {
            case: "the dual-layer SSE-KMS algorithm naming a key alias",
            rules: vec![Rule::by_default("aws:kms:dsse").with_key(KEY_ALIAS)],
            reset: false,
        },
        Configuration {
            case: "two rules, one of them naming a key",
            rules: vec![
                Rule::by_default(DEFAULT_SSE_ALGORITHM),
                Rule::by_default("aws:kms")
                    .with_key(KEY_ARN)
                    .with_bucket_key(true),
            ],
            reset: false,
        },
        Configuration {
            case: "a configuration naming the customer-key type itself",
            rules: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&[CUSTOMER_KEY_TYPE])],
            reset: false,
        },
        Configuration {
            case: "a configuration naming the value that blocks nothing",
            rules: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&[PERMITTED_TYPE])],
            reset: false,
        },
        Configuration {
            case: "a configuration withdrawn by a reset",
            rules: vec![Rule::by_default("aws:kms")
                .with_key(KEY_ID)
                .blocking(&[PERMITTED_TYPE])],
            reset: true,
        },
    ]
}

/// `PUT /<bucket>?encryption` addressed to `region`'s own endpoint.
async fn put_encryption_in(
    router: &MultiServiceRouter,
    region: &str,
    bucket: &str,
    rules: &[Rule],
) -> Answer {
    send_in_region(
        router,
        region,
        "PUT",
        &format!("/{bucket}?encryption"),
        &[],
        &configuration_payload(rules),
    )
    .await
}

/// `GET /<bucket>?encryption` addressed to `region`'s own endpoint.
async fn get_encryption_in(router: &MultiServiceRouter, region: &str, bucket: &str) -> Answer {
    send_in_region(
        router,
        region,
        "GET",
        &format!("/{bucket}?encryption"),
        &[],
        "",
    )
    .await
}

/// `DELETE /<bucket>?encryption` addressed to `region`'s own endpoint.
async fn delete_encryption_in(router: &MultiServiceRouter, region: &str, bucket: &str) -> Answer {
    send_in_region(
        router,
        region,
        "DELETE",
        &format!("/{bucket}?encryption"),
        &[],
        "",
    )
    .await
}

/// Read the configuration back and assert it reports `expected`, member by member and on the
/// bytes: one `BlockedEncryptionTypes` element per rule that has a set in force, each carrying
/// the values of that set.
async fn assert_reports(
    router: &MultiServiceRouter,
    region: &str,
    bucket: &str,
    case: &str,
    expected: &[Rule],
) {
    let read = get_encryption_in(router, region, bucket).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: GetBucketEncryption({bucket:?}) must answer 200, got {} with body {:?}",
        read.status,
        text(&read)
    );
    let reported = reported_rules(&read);
    assert_eq!(
        reported, expected,
        "case {case:?}: {bucket:?} must report {expected:?}, got {reported:?} (body {:?})",
        text(&read)
    );

    let carrying = expected
        .iter()
        .filter(|rule| rule.blocked_encryption_types.is_some())
        .count();
    let occurrences = text(&read).matches(&format!("<{BLOCKED_ELEMENT}>")).count();
    assert_eq!(
        occurrences, carrying,
        "case {case:?}: {bucket:?} must carry {carrying} <{BLOCKED_ELEMENT}> element(s), got \
         {occurrences} (body {:?})",
        text(&read)
    );
}

/// RULE: every rule a general purpose bucket reports carries the blocked set in force on the
/// bucket — the configuration's own where it named one, the customer-key type otherwise —
/// whatever Region the bucket was placed in and whatever its configuration names.
#[tokio::test]
async fn the_blocked_set_a_bucket_reports_does_not_depend_on_where_it_resides() {
    let router = router();
    for (location_index, (location, constraint)) in LOCATIONS.iter().enumerate() {
        let region = constraint_region(*constraint);
        for (form_index, configuration) in configurations().into_iter().enumerate() {
            let case = format!("{location} with {}", configuration.case);
            let bucket = format!("blocked-types-{location_index}-{form_index}");

            let created = create_bucket(&router, &bucket, *constraint, None).await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: CreateBucket({bucket:?}) must answer 200, got {} with body {:?}",
                created.status,
                text(&created)
            );

            if !configuration.rules.is_empty() {
                let put = put_encryption_in(&router, &region, &bucket, &configuration.rules).await;
                assert_eq!(
                    put.status, 200,
                    "case {case:?}: PutBucketEncryption({:?}) must answer 200, got {} with body \
                     {:?}",
                    configuration.rules,
                    put.status,
                    text(&put)
                );
            }

            // What the read must report: the rules the configuration named, each with the
            // settings the service resolves for a rule that named none of them
            // ([`as_reported`]), or the one rule a bucket nothing configured carries.
            let expected: Vec<Rule> = if configuration.rules.is_empty() {
                vec![default_rule()]
            } else {
                as_reported(&configuration.rules)
            };
            assert_reports(&router, &region, &bucket, &case, &expected).await;

            if configuration.reset {
                let reset = delete_encryption_in(&router, &region, &bucket).await;
                assert_eq!(
                    reset.status, 204,
                    "case {case:?}: DeleteBucketEncryption must answer the modelled 204, got {} \
                     with body {:?}",
                    reset.status,
                    text(&reset)
                );
                // Back in the state the create left the bucket in, blocked set included: the
                // setting belongs to the bucket, so withdrawing the configuration cannot leave
                // the bucket reporting none.
                assert_reports(
                    &router,
                    &region,
                    &bucket,
                    &format!("{case}, after the reset"),
                    &[default_rule()],
                )
                .await;
            }
        }
    }
}

/// RULE, the half that keeps the report from being a constant: the set reported is the set IN
/// FORCE, so a configuration that names one is reported with exactly that set — which is what
/// makes the reported member a reading of the bucket's state rather than a fixed element.
#[tokio::test]
async fn a_configuration_that_names_a_set_is_reported_with_that_set_in_every_region() {
    let router = router();
    let named: Vec<&str> = vec![PERMITTED_TYPE];
    for (index, (location, constraint)) in LOCATIONS.iter().enumerate() {
        let region = constraint_region(*constraint);
        let bucket = format!("blocked-types-named-{index}");
        let case = format!("{location}, a configuration naming {named:?}");

        let created = create_bucket(&router, &bucket, *constraint, None).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateBucket({bucket:?}) must answer 200, got {} with body {:?}",
            created.status,
            text(&created)
        );

        // Before: the set the bucket carries of its own, which is the one the service resolves
        // for every reader of the rules in force.
        let read = get_encryption_in(&router, &region, &bucket).await;
        let blocked: Vec<String> = reported_rules(&read)
            .into_iter()
            .filter_map(|rule| rule.blocked_encryption_types)
            .flatten()
            .collect();
        assert_eq!(
            blocked,
            default_blocked_encryption_types(),
            "case {case:?}: a bucket nothing configured must report the set it carries of its \
             own, got {blocked:?} (body {:?})",
            text(&read)
        );

        let rules = vec![Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&named)];
        let put = put_encryption_in(&router, &region, &bucket, &rules).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: PutBucketEncryption must answer 200, got {} with body {:?}",
            put.status,
            text(&put)
        );

        // After: the configuration's own set, not the bucket's default — and not both.
        let read = get_encryption_in(&router, &region, &bucket).await;
        let blocked: Vec<String> = reported_rules(&read)
            .into_iter()
            .filter_map(|rule| rule.blocked_encryption_types)
            .flatten()
            .collect();
        assert_eq!(
            blocked,
            named.iter().map(ToString::to_string).collect::<Vec<String>>(),
            "case {case:?}: the read must report the set the configuration named, got \
             {blocked:?} (body {:?})",
            text(&read)
        );
    }
}
