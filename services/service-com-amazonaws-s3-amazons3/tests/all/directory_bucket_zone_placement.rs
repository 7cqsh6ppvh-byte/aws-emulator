// SPDX-License-Identifier: CC0-1.0

//! `CreateBucket` places a directory bucket in ONE zone, and the two statements of that zone
//! a request carries have to agree.
//!
//! The rule under test: a create that asks for a directory bucket states the zone twice — in
//! `CreateBucketConfiguration$Location`'s `Name`, "the Zone ID of the Availability Zone (AZ)
//! or Local Zone (LZ) where the bucket will be created" (`LocationInfo`), and in the NAME
//! itself, which is `<base>--<zone-id>--x-s3` (Amazon S3 User Guide, *Directory bucket naming
//! rules*). A create whose two statements disagree is refused, and WHICH refusal says which
//! half of the request the caller has to fix:
//!
//! * the name is a directory bucket's and carries ANOTHER zone than the `Location` does — the
//!   name is well formed and it is the PLACEMENT the request states twice over, so the refusal
//!   names the location configuration: HTTP 400 `InvalidRequest` with "Invalid Name value for
//!   Location configuration.";
//! * the name carries the `--x-s3` suffix but states no zone before it, so S3 can hold no
//!   directory bucket under it: HTTP 400 `InvalidBucketName` with the sentence that code
//!   publishes, naming the rejected name in `<BucketName>`;
//! * the name does not carry the suffix at all, so it addresses the general purpose surface
//!   rather than the S3 Express One Zone one, and a body placing a directory bucket is one
//!   that surface publishes no schema for: HTTP 400 `MalformedXML` with the sentence that code
//!   publishes.
//!
//! A client branching on `InvalidRequest` against `InvalidBucketName` reads "the name is in
//! the wrong zone" apart from "the name is malformed", and retry logic keyed on one does not
//! fire for the other.
//!
//! The rows differ along what the rule generalises over: the kind of zone the location names
//! (an Availability Zone and a Local Zone), which of the two zone ids differs and how (a
//! different zone of the same Region, a zone of another Region, the same zone spelled in
//! another case), and each way a name can fail to state a zone at all. Every assertion drives
//! a real HTTP request through the router, so what is pinned is the wire document.

use super::bucket_lifecycle::{head_bucket, router};
use super::directory_bucket_sessions_and_appends::{
    create_directory_bucket, directory_configuration,
};
use super::object_and_tagging_roundtrip::text;

/// The code S3 answers a create whose `Location` and bucket name state different zones, and
/// the sentence it carries — fixed text in full, with neither zone id in it.
const INVALID_REQUEST: &str = "InvalidRequest";
/// See [`INVALID_REQUEST`].
const INVALID_LOCATION_NAME_MESSAGE: &str = "Invalid Name value for Location configuration.";

/// The code S3 answers a name it can hold no bucket under, and the sentence its published
/// error list states for it.
const INVALID_BUCKET_NAME: &str = "InvalidBucketName";
/// See [`INVALID_BUCKET_NAME`].
const INVALID_BUCKET_NAME_MESSAGE: &str = "The specified bucket is not valid.";

/// The code S3 answers a body that does not validate against the schema published for the
/// surface the request addressed, and the sentence its published error list states for it.
const MALFORMED_XML: &str = "MalformedXML";
/// See [`MALFORMED_XML`].
const MALFORMED_XML_MESSAGE: &str =
    "The XML you provided was not well-formed or did not validate against our published schema";

/// One row: the case, the name the create asks for, the location type and zone id its
/// configuration names, and the refusal it earns (`None` for a create that is served).
type Row = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<(&'static str, &'static str)>,
);

/// RULE: a directory-bucket create is served only when the zone its `Location` names is the
/// zone its NAME carries; a name carrying another zone is refused for the location
/// configuration, and one carrying no zone at all for the name.
#[tokio::test]
async fn a_directory_bucket_name_states_the_zone_its_location_names() {
    let router = router();
    let rows: [Row; 9] = [
        (
            "an Availability Zone whose name states the same zone",
            "placed--use1-az4--x-s3",
            "AvailabilityZone",
            "use1-az4",
            None,
        ),
        (
            // A Local Zone OF the endpoint's Region: a directory bucket is placed in a zone
            // of the Region whose endpoint the create reached.
            "a Local Zone whose name states the same zone",
            "placed--use1-atl1-az1--x-s3",
            "LocalZone",
            "use1-atl1-az1",
            None,
        ),
        (
            "a name carrying another zone of the same Region",
            "other-zone--use1-az5--x-s3",
            "AvailabilityZone",
            "use1-az4",
            Some((INVALID_REQUEST, INVALID_LOCATION_NAME_MESSAGE)),
        ),
        (
            "a name carrying a zone of another Region",
            "other-region--use1-az4--x-s3",
            "AvailabilityZone",
            "usw2-az1",
            Some((INVALID_REQUEST, INVALID_LOCATION_NAME_MESSAGE)),
        ),
        (
            "a Local Zone name carrying another Local Zone",
            "other-local--use1-atl1-az1--x-s3",
            "LocalZone",
            "use1-bos1-az1",
            Some((INVALID_REQUEST, INVALID_LOCATION_NAME_MESSAGE)),
        ),
        (
            // A zone id is compared as the two halves of the request spell it: a bucket name
            // carries no upper-case letter at all, so a location naming the same zone in
            // another case states a zone the name does not.
            "a location naming the same zone in another case",
            "cased--use1-az4--x-s3",
            "AvailabilityZone",
            "USE1-AZ4",
            Some((INVALID_REQUEST, INVALID_LOCATION_NAME_MESSAGE)),
        ),
        (
            "a name without the directory-bucket suffix",
            "unsuffixed--use1-az4",
            "AvailabilityZone",
            "use1-az4",
            Some((MALFORMED_XML, MALFORMED_XML_MESSAGE)),
        ),
        (
            "a name whose suffix is there but states no zone",
            "zoneless--x-s3",
            "AvailabilityZone",
            "use1-az4",
            Some((INVALID_BUCKET_NAME, INVALID_BUCKET_NAME_MESSAGE)),
        ),
        (
            "a name that is a zone and a suffix with no base before them",
            "--use1-az4--x-s3",
            "AvailabilityZone",
            "use1-az4",
            Some((INVALID_BUCKET_NAME, INVALID_BUCKET_NAME_MESSAGE)),
        ),
    ];

    for (case, name, location_type, zone_id, refusal) in rows {
        let created = create_directory_bucket(
            &router,
            name,
            &directory_configuration(
                Some(location_type),
                Some(zone_id),
                None,
                Some("Directory"),
            ),
        )
        .await;
        let Some((code, message)) = refusal else {
            assert_eq!(
                created.status, 200,
                "case {case:?}: the zone the name states is the zone the location names, \
                 expected HTTP 200, got {} with body {:?}",
                created.status,
                text(&created)
            );
            continue;
        };
        assert_eq!(
            created.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            created.status,
            text(&created)
        );
        assert_eq!(
            created.error_code(),
            code,
            "case {case:?}: expected the error code {code:?}, got {:?}",
            created.error_code()
        );
        assert_eq!(
            created.error_message(),
            message,
            "case {case:?}: expected the message {message:?}, got {:?}",
            created.error_message()
        );
        // The name refusal names the rejected name, and the location one echoes nothing of
        // the request: its sentence is about the member, and neither zone id appears in the
        // document at all.
        let named = created.element("BucketName");
        match code {
            INVALID_BUCKET_NAME => assert_eq!(
                named.as_deref(),
                Some(name),
                "case {case:?}: the name refusal must name the rejected bucket, got {named:?} \
                 in {:?}",
                text(&created)
            ),
            _ => {
                let document = text(&created);
                assert!(
                    !document.contains(zone_id),
                    "case {case:?}: the location refusal must echo no zone of the request, \
                     got {document:?}"
                );
            }
        }
        // And a refused create wrote nothing: the name holds no bucket afterwards.
        let read = head_bucket(&router, name).await;
        assert_ne!(
            read.status, 200,
            "case {case:?}: a refused create must leave no bucket behind, got HTTP {} from \
             the read",
            read.status
        );
    }
}
