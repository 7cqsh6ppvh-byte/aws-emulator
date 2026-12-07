// SPDX-License-Identifier: CC0-1.0

//! What a DIRECTORY bucket's name may be, and which zone it may be placed in.
//!
//! The rules under test, both of them about the name S3 Express One Zone holds a bucket under
//! and the zone that name states:
//!
//! * the NAME follows the published directory-bucket naming rules (Amazon S3 User Guide,
//!   *Directory bucket naming rules*): the whole name is between 3 and 63 characters,
//!   consists only of lowercase letters, numbers and hyphens, begins and ends with a letter or
//!   number — the base name included, since what follows it is the zone id the rules place
//!   there — and includes the zone id, in the format `bucket-base-name--zone-id--x-s3`. A name
//!   outside them is refused HTTP 400 `InvalidBucketName`, naming the rejected name in
//!   `<BucketName>`, and no bucket comes into being under it.
//! * the ZONE is a zone of the Region whose endpoint the create reached that the storage class
//!   is offered in, of the kind the request's `DataRedundancy` states: "the name of the
//!   location is the Zone ID of the Availability Zone (AZ) or Local Zone (LZ) where the bucket
//!   will be created" (`LocationInfo$Name`), "for directory buckets, you must make requests
//!   for this API operation to the Regional endpoint" (`CreateBucket`'s own documentation), and
//!   "the number of Zone (Availability Zone or Local Zone) that's used for redundancy for the
//!   bucket" (`BucketInfo$DataRedundancy`) is that one zone's. A name stating a zone S3
//!   Express One Zone is not offered in, or a zone of another Region than the endpoint, is a
//!   name S3 holds no bucket under (`InvalidBucketName`); a request whose redundancy names the
//!   other KIND of zone than its zone id states — a `LocalZone` location naming an
//!   Availability Zone included, since the location type is what implies the redundancy when
//!   the request names none — describes a bucket kept in a zone it is not placed in, which is
//!   refused `InvalidRequest` naming that `DataRedundancy`, and a location TYPE naming the
//!   other kind than its own `Name` does is refused `InvalidRequest` with the sentence that
//!   shape states for itself.
//!
//! And what a read then reports: `HeadBucket` answers the zone the create placed the bucket in
//! and the kind of zone it is (`x-amz-bucket-location-name`, `x-amz-bucket-location-type`),
//! which a general purpose bucket, placed in no zone, reports neither of.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the
//! wire document.

use super::bucket_lifecycle::{head_bucket, router, send_in_region, Answer};
use super::directory_bucket_sessions_and_appends::{
    create_directory_bucket, directory_configuration,
};
use super::object_and_tagging_roundtrip::{bucket, text};
use smithy_server_runtime::MultiServiceRouter;

/// The code S3 answers a name it holds no bucket under, and the sentence its published error
/// list states for it.
const INVALID_BUCKET_NAME: &str = "InvalidBucketName";
/// See [`INVALID_BUCKET_NAME`].
const INVALID_BUCKET_NAME_MESSAGE: &str = "The specified bucket is not valid.";

/// The code S3 answers a configuration it cannot carry out, and the sentence that names the
/// `Bucket` configuration's member at fault.
const INVALID_REQUEST: &str = "InvalidRequest";
/// See [`INVALID_REQUEST`].
const INVALID_DATA_REDUNDANCY_MESSAGE: &str =
    "Invalid Data Redundancy value for Bucket configuration.";
/// The sentence the modelled `InvalidRequest` shape states for itself, which S3 answers a
/// combination of members it cannot carry out with.
const INVALID_REQUEST_MESSAGE: &str = "A parameter or header in your request isn't valid. For \
                                       details, see the description of this API operation.";

/// The longest name a directory bucket may have — "directory bucket names must be between 3
/// (min) and 63 (max) characters long" (Amazon S3 User Guide, *Directory bucket naming
/// rules*), counted over the WHOLE name.
const MAX_NAME_CHARS: usize = 63;

/// A zone the published set for its Region carries, used wherever a row varies something
/// other than the zone.
const SERVED_ZONE: &str = "use1-az4";

/// The name `base` states for a bucket placed in [`SERVED_ZONE`].
fn name_in_the_served_zone(base: &str) -> String {
    format!("{base}--{SERVED_ZONE}--x-s3")
}

/// `PUT /<bucket>` — `CreateBucket` carrying a directory-bucket configuration, addressed to
/// and signed for `region`'s own endpoint, which is what tells the emulator which Region's
/// zones the create may place its bucket in ("for directory buckets, you must make requests
/// for this API operation to the Regional endpoint", `CreateBucket`'s own documentation).
async fn create_in_region(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    configuration: &str,
) -> Answer {
    send_in_region(router, region, "PUT", &format!("/{name}"), &[], configuration).await
}

/// `HEAD /<bucket>` — `HeadBucket` at that same Region's endpoint.
async fn head_in_region(router: &MultiServiceRouter, region: &str, name: &str) -> Answer {
    send_in_region(router, region, "HEAD", &format!("/{name}"), &[], "").await
}

/// RULE: a directory bucket comes into being only under a name the published directory-bucket
/// naming rules admit; every other name is refused `InvalidBucketName` with the rejected name
/// in `<BucketName>`, and nothing is written under it.
///
/// The rows differ along what the rule generalises over: which sentence of the rules the name
/// breaks (the length, the character class, the ends of the base name, the zone the name has
/// to include), and the length is driven at the published bound and one character past it.
#[tokio::test]
async fn a_directory_bucket_name_follows_the_published_naming_rules() {
    let router = router();
    // The base name that makes the whole name exactly as long as the rules allow, and the one
    // that makes it one character longer.
    let suffix_chars = name_in_the_served_zone("").len();
    let longest = "b".repeat(MAX_NAME_CHARS - suffix_chars);
    let too_long = "b".repeat(MAX_NAME_CHARS - suffix_chars + 1);

    // (case, the name the create asks for, whether S3 holds a bucket under it)
    let rows: [(&str, String, bool); 10] = [
        (
            "a base name of lowercase letters",
            name_in_the_served_zone("base"),
            true,
        ),
        (
            "a base name carrying digits and an inner hyphen",
            name_in_the_served_zone("base-9-name"),
            true,
        ),
        (
            "a name exactly as long as the rules allow",
            name_in_the_served_zone(&longest),
            true,
        ),
        (
            "a name one character longer than the rules allow",
            name_in_the_served_zone(&too_long),
            false,
        ),
        (
            "a base name starting with a hyphen",
            name_in_the_served_zone("-leading"),
            false,
        ),
        (
            "a base name ending with a hyphen",
            name_in_the_served_zone("trailing-"),
            false,
        ),
        (
            "a base name carrying an upper-case letter",
            name_in_the_served_zone("baseName"),
            false,
        ),
        (
            "a base name carrying a period",
            name_in_the_served_zone("base.name"),
            false,
        ),
        (
            "no base name at all",
            name_in_the_served_zone(""),
            false,
        ),
        (
            "a name whose suffix is there but states no zone",
            "zoneless--x-s3".to_string(),
            false,
        ),
    ];

    for (case, name, served) in rows {
        let created = create_directory_bucket(
            &router,
            &name,
            &directory_configuration(
                Some("AvailabilityZone"),
                Some(SERVED_ZONE),
                None,
                Some("Directory"),
            ),
        )
        .await;
        if served {
            assert_eq!(
                created.status,
                200,
                "case {case:?} ({name:?}): the published rules admit this name, expected HTTP \
                 200, got {} with body {:?}",
                created.status,
                text(&created)
            );
            continue;
        }
        assert_eq!(
            (
                created.status,
                created.error_code().as_str(),
                created.error_message().as_str()
            ),
            (400, INVALID_BUCKET_NAME, INVALID_BUCKET_NAME_MESSAGE),
            "case {case:?} ({name:?}): expected 400 {INVALID_BUCKET_NAME} \
             {INVALID_BUCKET_NAME_MESSAGE:?}, got {} {:?} {:?}",
            created.status,
            created.error_code(),
            created.error_message()
        );
        // The name refusal names the rejected name, and a refused create leaves nothing
        // behind: the name holds no bucket afterwards.
        let named = created.element("BucketName");
        assert_eq!(
            named.as_deref(),
            Some(name.as_str()),
            "case {case:?}: the refusal must name the rejected bucket, got {named:?} in {:?}",
            text(&created)
        );
        let read = head_bucket(&router, &name).await;
        assert_ne!(
            read.status, 200,
            "case {case:?}: a refused create must leave no bucket behind, got HTTP {} from the \
             read",
            read.status
        );
    }
}

/// RULE: a directory bucket is placed only in a zone of the Region whose endpoint the create
/// reached that S3 Express One Zone is offered in, and only with the redundancy that zone's
/// KIND implies — so a name stating a zone the published set of its Region omits, or a zone of
/// another Region than the endpoint, is refused for the NAME, and a request whose redundancy
/// names the other kind of zone than its zone id states is refused for its `DataRedundancy`.
///
/// The rows differ along what the rule generalises over: the Region the create is addressed
/// to, the kind of zone (an Availability Zone and a Local Zone), whether the redundancy is
/// named or implied by the location type, which half states the other kind, and a Region whose
/// published set this emulator carries none of — tested on zones this issue did not cite as
/// well as on the one it did.
#[tokio::test]
async fn a_directory_bucket_is_placed_only_in_a_zone_the_storage_class_is_offered_in() {
    let router = router();

    // (case, the Region whose endpoint the create is addressed to, zone id, location type, the
    // redundancy the request names, the refusal it earns)
    type Row = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
        Option<(&'static str, &'static str)>,
    );
    let rows: [Row; 11] = [
        (
            "an Availability Zone of the published set, redundancy implied",
            "us-east-1",
            "use1-az4",
            "AvailabilityZone",
            None,
            None,
        ),
        (
            "another Availability Zone of the same published set, redundancy named",
            "us-east-1",
            "use1-az6",
            "AvailabilityZone",
            Some("SingleAvailabilityZone"),
            None,
        ),
        (
            "an Availability Zone of another Region's published set, at that Region's endpoint",
            "us-west-2",
            "usw2-az1",
            "AvailabilityZone",
            None,
            None,
        ),
        (
            // A Region whose published set this emulator carries none of: what is known of
            // such a zone is its form and the Region it belongs to, so a name stating it is
            // served at that Region's endpoint.
            "an Availability Zone of a Region no published set is carried for",
            "eu-central-1",
            "euc1-az1",
            "AvailabilityZone",
            None,
            None,
        ),
        (
            "a Local Zone of the endpoint's Region, redundancy named",
            "us-west-2",
            "usw2-lax1-az1",
            "LocalZone",
            Some("SingleLocalZone"),
            None,
        ),
        (
            "an Availability Zone the published set of its Region omits",
            "us-west-2",
            "usw2-az2",
            "AvailabilityZone",
            None,
            Some((INVALID_BUCKET_NAME, INVALID_BUCKET_NAME_MESSAGE)),
        ),
        (
            "another Region's Availability Zone that its published set omits",
            "us-east-1",
            "use1-az1",
            "AvailabilityZone",
            None,
            Some((INVALID_BUCKET_NAME, INVALID_BUCKET_NAME_MESSAGE)),
        ),
        (
            // A zone the storage class IS offered in, but of another Region than the endpoint
            // the create reached: that endpoint places a bucket in its own Region alone.
            "an Availability Zone of another Region than the endpoint",
            "us-east-1",
            "usw2-az1",
            "AvailabilityZone",
            None,
            Some((INVALID_BUCKET_NAME, INVALID_BUCKET_NAME_MESSAGE)),
        ),
        (
            // The location type implies the redundancy a request that names none states: a
            // `LocalZone` location naming an Availability Zone states a Local Zone's
            // redundancy for a bucket placed in an Availability Zone.
            "a Local Zone location naming an Availability Zone",
            "us-west-2",
            "usw2-az1",
            "LocalZone",
            None,
            Some((INVALID_REQUEST, INVALID_DATA_REDUNDANCY_MESSAGE)),
        ),
        (
            "an Availability Zone location naming a Local Zone",
            "us-west-2",
            "usw2-lax1-az1",
            "AvailabilityZone",
            None,
            Some((INVALID_REQUEST, INVALID_DATA_REDUNDANCY_MESSAGE)),
        ),
        (
            // The redundancy this one names IS the zone's, so what is left disagreeing is the
            // location type itself: it names the other kind of zone than its own `Name` does.
            "an Availability Zone location naming a Local Zone and its redundancy",
            "us-west-2",
            "usw2-lax1-az1",
            "AvailabilityZone",
            Some("SingleLocalZone"),
            Some((INVALID_REQUEST, INVALID_REQUEST_MESSAGE)),
        ),
    ];

    for (index, (case, region, zone_id, location_type, redundancy, refusal)) in
        rows.into_iter().enumerate()
    {
        let name = format!("dbzone{index}--{zone_id}--x-s3");
        let created = create_in_region(
            &router,
            region,
            &name,
            &directory_configuration(
                Some(location_type),
                Some(zone_id),
                redundancy,
                Some("Directory"),
            ),
        )
        .await;
        let Some((code, message)) = refusal else {
            assert_eq!(
                created.status,
                200,
                "case {case:?} ({name:?} in {region}): the storage class is offered in this \
                 zone, expected HTTP 200, got {} with body {:?}",
                created.status,
                text(&created)
            );
            // And the bucket is placed in that zone: the read reports it back.
            let read = head_in_region(&router, region, &name).await;
            assert_eq!(
                read.header("x-amz-bucket-location-name").as_deref(),
                Some(zone_id),
                "case {case:?}: the read must report the zone the create placed the bucket in, \
                 got {:?}",
                read.header("x-amz-bucket-location-name")
            );
            continue;
        };
        assert_eq!(
            (
                created.status,
                created.error_code().as_str(),
                created.error_message().as_str()
            ),
            (400, code, message),
            "case {case:?} ({name:?} in {region}): expected 400 {code} {message:?}, got {} {:?} \
             {:?}",
            created.status,
            created.error_code(),
            created.error_message()
        );
        let read = head_in_region(&router, region, &name).await;
        assert_ne!(
            read.status, 200,
            "case {case:?}: a refused create must leave no bucket behind, got HTTP {} from the \
             read",
            read.status
        );
    }
}

/// RULE: a read of a directory bucket reports the zone it was placed in and the kind of zone
/// that is — the placement the create recorded, which is the zone its own name states — while
/// a general purpose bucket, placed in no zone, reports neither; both report the Region.
///
/// The rows differ along what the rule generalises over: the kind of zone the bucket is placed
/// in (an Availability Zone and a Local Zone of two different Regions), and a bucket of the
/// other KIND, which has no placement to report.
#[tokio::test]
async fn a_read_reports_the_zone_the_create_placed_the_bucket_in() {
    let router = router();

    // (case, the Region whose endpoint serves the bucket, the bucket name, the zone it is
    // placed in with the location type, when it is a directory bucket)
    type ReadRow = (
        &'static str,
        &'static str,
        &'static str,
        Option<(&'static str, &'static str)>,
    );
    let rows: [ReadRow; 3] = [
        (
            "a bucket in an Availability Zone",
            "us-east-1",
            "dbread-az--use1-az5--x-s3",
            Some(("use1-az5", "AvailabilityZone")),
        ),
        (
            "a bucket in a Local Zone of another Region",
            "us-west-2",
            "dbread-lz--usw2-lax1-az1--x-s3",
            Some(("usw2-lax1-az1", "LocalZone")),
        ),
        (
            "a general purpose bucket",
            "us-east-1",
            "dbread-general-purpose",
            None,
        ),
    ];

    for (case, region, name, placement) in rows {
        match placement {
            Some((zone_id, location_type)) => {
                let created = create_in_region(
                    &router,
                    region,
                    name,
                    &directory_configuration(
                        Some(location_type),
                        Some(zone_id),
                        None,
                        Some("Directory"),
                    ),
                )
                .await;
                assert_eq!(
                    created.status,
                    200,
                    "case {case:?}: the bucket must be created first, got {} with body {:?}",
                    created.status,
                    text(&created)
                );
            }
            None => bucket(&router, name).await,
        }

        let read = head_in_region(&router, region, name).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the read must be served, got HTTP {}",
            read.status
        );
        let reported = (
            read.header("x-amz-bucket-location-name"),
            read.header("x-amz-bucket-location-type"),
        );
        let expected = (
            placement.map(|(zone_id, _)| zone_id.to_string()),
            placement.map(|(_, location_type)| location_type.to_string()),
        );
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the location {expected:?}, got {reported:?}"
        );
        // The Region is reported whatever the kind of bucket: it is the Region of the endpoint
        // the create was served on, which is the Region the bucket is recorded in.
        assert_eq!(
            read.header("x-amz-bucket-region").as_deref(),
            Some(region),
            "case {case:?}: expected the endpoint's Region, got {:?}",
            read.header("x-amz-bucket-region")
        );
    }
}
