// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for how `CopyFpgaImage` tells its TWO refusals of one request shape
//! apart, driven over the wire the service actually speaks — `ec2Query`, through the crate's
//! shared [`super::ec2_query`] harness.
//!
//! The rule under test: the two members a copy is refused on are judged INDEPENDENTLY, so
//! each refusal reports its own cause.
//!
//! * `SourceRegion` — "the Region that contains the source AFI" — has to name a Region, so a
//!   value that names none is 400 `InvalidParameterValue` with `Region name '<value>' is
//!   invalid.`, naming the value the request sent and nothing about the identifier beside it;
//! * the source identifier is resolved by what EC2 can READ as an AFI id: the SHORT printed
//!   form — whose eight hexadecimal digits ARE the identifier — and a LONG-form identifier
//!   this service issued are both read, so one of them the account holds no AFI under is a
//!   lookup MISS (400 `InvalidFpgaImageID.NotFound` with `Image ID '<id>' not found.`), while
//!   a value it cannot read — one outside the printed form, and a hand-written long-form
//!   identifier no issue of this kind ever produced, EC2's long id form being an obfuscated
//!   identifier it decodes before any lookup — is the unreadable-id refusal, 400
//!   `InvalidFpgaImageID.Malformed` with `Image ID '<id>' is invalid.`.
//!
//! So ONE unresolved identifier draws TWO different answers depending only on the
//! `SourceRegion` member beside it, and the lookup miss is never collapsed into the
//! unreadable-id refusal: a caller can tell a typed-wrong identifier from an AFI that does
//! not exist, which is what the codes the rest of the service's AFI operations answer for the
//! same two causes are for.
//!
//! Each table row is a distinct input along what the rule generalises over — which digits an
//! unresolved identifier carries and which published form it takes, the WAY a value fails to
//! be one this service can read, the WAY a value fails to be a Region code, and which Region
//! of the partition a resolvable request names — so no row is the specification. The
//! expected codes and sentences are written out here rather than read from the service, and
//! the reading each row is classified by is spelled out in [`reads_as_an_afi_id`]
//! independently of the service's own reader, so this suite pins the refusals and not the
//! code that composes them.

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, regions_in_partition_of};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, error_message, indexed};
use super::fpga_image_tasks_and_volume_io::seed_fpga_image;
use super::volume_lifecycle::{REGION, p};

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL_STATUS: u16 = 400;

/// The code a member that has to name a Region is refused with when it names none.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The code the copy answers for a source identifier inside the issued AFI-id form that the
/// account holds no AFI under.
const NOT_FOUND_CODE: &str = "InvalidFpgaImageID.NotFound";

/// The code the copy answers for a value that is no AFI id at all.
const MALFORMED_CODE: &str = "InvalidFpgaImageID.Malformed";

/// The prefix EC2 issues an Amazon FPGA Image id under.
const AFI_PREFIX: &str = "afi-";

/// Whether `id` is a value this copy can READ as an AFI id, for a value written out BY HAND:
/// the `afi-` prefix followed by exactly 8 lowercase hexadecimal digits — EC2's SHORT printed
/// form, whose digits ARE the identifier — of which not every digit is `0`.
///
/// A hand-written LONG-form value is NOT one: EC2's long id form is an obfuscated identifier
/// the service decodes before it resolves anything, and no issue of this kind ever produced the
/// identifier such a value carries, so there is nothing to decode. (A long-form id this service
/// DID issue is read — `super::fpga_image_unresolvable_id_refusals` drives that side, through
/// an AFI it creates and deletes.)
///
/// WRITTEN OUT HERE, from EC2's printed resource-id forms as the service's own reader documents
/// them (`ec2::state::fpga_image_id_is_readable`), so a row's classification does not come from
/// the code under test.
fn reads_as_an_afi_id(id: &str) -> bool {
    let Some(suffix) = id.strip_prefix(AFI_PREFIX) else {
        return false;
    };
    suffix.len() == 8
        && suffix
            .chars()
            .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit))
        && suffix.chars().any(|digit| digit != '0')
}

/// Whether `id` is in one of the two forms EC2 PRINTS an AFI id in: the `afi-` prefix followed
/// by exactly 8 or 17 lowercase hexadecimal digits, of which not every digit is `0`.
///
/// WRITTEN OUT HERE for the same reason [`reads_as_an_afi_id`] is: it classifies the id the
/// copy MINTS, which is one of this service's own issues and so a value it reads back.
fn is_in_a_published_id_form(id: &str) -> bool {
    let Some(suffix) = id.strip_prefix(AFI_PREFIX) else {
        return false;
    };
    (suffix.len() == 8 || suffix.len() == 17)
        && suffix
            .chars()
            .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit))
        && suffix.chars().any(|digit| digit != '0')
}

/// `(case, the identifier)`: every row is one this copy READS as an AFI id, and the account
/// holds no AFI under any of them.
const UNRESOLVED_SOURCES: [(&str, &str); 3] = [
    ("the short id form", "afi-01234567"),
    ("a short-form id of the highest digits", "afi-ffffffff"),
    ("a short-form id of the lowest digits above the placeholder", "afi-00000001"),
];

/// `(case, the value)`: every row is one this copy CANNOT read as an AFI id, each for a
/// different reason, so it can read none of them as an identifier at all.
const UNREADABLE_SOURCES: [(&str, &str); 7] = [
    ("the prefix alone", "afi-"),
    ("no prefix at all", "0123456789abcdef0"),
    ("another resource kind's prefix", "ami-0123456789abcdef0"),
    (
        "a suffix outside the hexadecimal alphabet",
        "afi-0123456789abcdefg",
    ),
    ("the null id in the long form", "afi-00000000000000000"),
    (
        "a hand-written long-form identifier no issue of this kind produced",
        "afi-0123456789abcdef0",
    ),
    (
        "another hand-written long-form identifier, above every one the mint has reached",
        "afi-9876543210fedcba9",
    ),
];

/// `(case, the value)`: every row fails to be a Region code, each in a different way.
const VALUES_THAT_NAME_NO_REGION: [(&str, &str); 5] = [
    ("a Region code of no Region AWS has", "xx-central-1"),
    ("an Availability Zone rather than a Region", "us-west-2a"),
    ("an uppercase Region code", "US-WEST-2"),
    ("a Region code with no number", "eu-west"),
    ("words that are not a Region code", "not-a-region"),
];

/// `(case, the Region)`: Regions of the account's partition a copy may name as its source
/// Region, including the one the call is signed for. Each row is held to the partition's own
/// catalog by the assertions below rather than trusted as written.
const REGIONS_OF_THE_PARTITION: [(&str, &str); 3] = [
    ("the Region the call is signed for", REGION),
    ("another Region of the partition", "us-east-1"),
    ("a Region in another geography", "eu-central-1"),
];

/// The parameters of a copy of `source_fpga_image_id` out of `source_region`.
fn copy_params(source_fpga_image_id: &str, source_region: &str) -> Params {
    vec![
        p("SourceFpgaImageId", source_fpga_image_id),
        p("SourceRegion", source_region),
    ]
}

/// One `CopyFpgaImage` call signed for the Region the suite works in.
async fn copy(
    router: &MultiServiceRouter,
    source_fpga_image_id: &str,
    source_region: &str,
) -> (u16, String) {
    let params = copy_params(source_fpga_image_id, source_region);
    super::ec2_query::call(router, REGION, "CopyFpgaImage", &params).await
}

/// How many AFIs the account holds right now.
fn stored_afi_count(engine: &engine::InMemoryEngine) -> usize {
    let store = engine.state::<Ec2State>();
    let guard = store.lock();
    guard.fpga_images.len()
}

/// The two refusals of ONE unresolved source identifier differ, and each reports its own
/// cause: the `SourceRegion` value that names no Region while that member is wrong, and the
/// missing AFI as soon as the member names a Region.
#[tokio::test]
async fn a_region_that_names_none_and_a_source_that_is_missing_are_two_refusals() {
    let (router, engine) = emulator();

    // A stored AFI the account DOES hold, so every row below is unresolved because of the
    // identifier it names rather than because the store is empty.
    let (stored_id, _) = seed_fpga_image(&engine, "a-stored-afi");
    let stored_before = stored_afi_count(&engine);
    let catalog = regions_in_partition_of(REGION);

    for (source_case, source_fpga_image_id) in UNRESOLVED_SOURCES {
        assert!(
            reads_as_an_afi_id(source_fpga_image_id),
            "case {source_case:?}: {source_fpga_image_id:?} has to be a value the copy reads \
             as an AFI id"
        );
        assert_ne!(
            source_fpga_image_id, stored_id,
            "case {source_case:?}: the row must name an id the account holds no AFI under, \
             got the stored {stored_id:?}"
        );

        for (region_case, source_region) in VALUES_THAT_NAME_NO_REGION {
            assert!(
                !catalog.contains(&source_region),
                "case {region_case:?}: {source_region:?} must not be in the Region catalog, \
                 got {catalog:?}"
            );
            let case = format!("{source_case} out of {region_case}");

            // The member that names no Region is what this request is refused for, and the
            // refusal names the value the request sent.
            let (status, body) = copy(&router, source_fpga_image_id, source_region).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            let region_code = error_code(&body);
            assert_eq!(
                region_code, INVALID_PARAMETER_VALUE,
                "case {case:?}: expected the code {INVALID_PARAMETER_VALUE:?}, got \
                 {region_code:?} in {body}"
            );
            let region_message = error_message(&body);
            let expected_region_message = format!("Region name '{source_region}' is invalid.");
            assert_eq!(
                region_message, expected_region_message,
                "case {case:?}: expected the message {expected_region_message:?}, got \
                 {region_message:?}"
            );

            // The SAME identifier, with a Region named: what is left is the AFI the account
            // holds none of, so the answer is the lookup miss and not the unreadable-id
            // refusal.
            for (valid_case, valid_region) in REGIONS_OF_THE_PARTITION {
                let case = format!("{source_case} out of {valid_case}");
                assert!(
                    catalog.contains(&valid_region),
                    "case {case:?}: {valid_region:?} has to be in the Region catalog, got \
                     {catalog:?}"
                );
                let (status, body) = copy(&router, source_fpga_image_id, valid_region).await;
                assert_eq!(
                    status, REFUSAL_STATUS,
                    "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body \
                     {body}"
                );
                let found_code = error_code(&body);
                assert_eq!(
                    found_code, NOT_FOUND_CODE,
                    "case {case:?}: expected the code {NOT_FOUND_CODE:?}, got {found_code:?} \
                     in {body}"
                );
                let found_message = error_message(&body);
                let expected_found_message =
                    format!("Image ID '{source_fpga_image_id}' not found.");
                assert_eq!(
                    found_message, expected_found_message,
                    "case {case:?}: expected the message {expected_found_message:?}, got \
                     {found_message:?}"
                );

                // The two refusals of one request shape are distinguishable, which is the
                // whole point of judging the two members apart.
                assert_ne!(
                    found_code, region_code,
                    "case {case:?}: the source refusal {found_code:?} must differ from the \
                     Region refusal {region_code:?}"
                );
                assert_ne!(
                    found_message, region_message,
                    "case {case:?}: the source refusal {found_message:?} must differ from the \
                     Region refusal {region_message:?}"
                );
            }
        }
    }

    assert_eq!(
        stored_afi_count(&engine),
        stored_before,
        "a refused copy writes nothing: expected {stored_before} stored, got {}",
        stored_afi_count(&engine)
    );
}

/// The source lookup tells a value it cannot READ from an AFI that is MISSING: a value the
/// service cannot read as an AFI id is the unreadable-id refusal, one it can read that
/// resolves to no AFI is the lookup miss, and the two carry different codes and different
/// sentences — whichever Region of the partition the request named the source in.
#[tokio::test]
async fn an_unreadable_source_and_a_missing_source_carry_different_refusals() {
    let (router, engine) = emulator();
    seed_fpga_image(&engine, "a-stored-afi");
    let stored_before = stored_afi_count(&engine);

    for (region_case, source_region) in REGIONS_OF_THE_PARTITION {
        for (source_case, source_fpga_image_id) in UNREADABLE_SOURCES {
            assert!(
                !reads_as_an_afi_id(source_fpga_image_id),
                "case {source_case:?}: {source_fpga_image_id:?} has to be a value the copy \
                 cannot read as an AFI id"
            );
            let case = format!("{source_case} out of {region_case}");
            let (status, body) = copy(&router, source_fpga_image_id, source_region).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, MALFORMED_CODE,
                "case {case:?}: expected the code {MALFORMED_CODE:?}, got {code:?} in {body}"
            );
            let message = error_message(&body);
            let expected = format!("Image ID '{source_fpga_image_id}' is invalid.");
            assert_eq!(
                message, expected,
                "case {case:?}: expected the message {expected:?}, got {message:?}"
            );
        }

        for (source_case, source_fpga_image_id) in UNRESOLVED_SOURCES {
            let case = format!("{source_case} out of {region_case}");
            let (status, body) = copy(&router, source_fpga_image_id, source_region).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, NOT_FOUND_CODE,
                "case {case:?}: expected the code {NOT_FOUND_CODE:?}, got {code:?} in {body}"
            );
            let message = error_message(&body);
            let expected = format!("Image ID '{source_fpga_image_id}' not found.");
            assert_eq!(
                message, expected,
                "case {case:?}: expected the message {expected:?}, got {message:?}"
            );
        }
    }

    assert_eq!(
        stored_afi_count(&engine),
        stored_before,
        "no refused copy writes anything: expected {stored_before} stored, got {}",
        stored_afi_count(&engine)
    );
}

/// Neither refusal is a blanket answer: a source the account DOES hold, named out of a Region
/// of the partition, is copied — and the copy reads back through `DescribeFpgaImages`.
#[tokio::test]
async fn a_stored_source_named_in_a_region_of_the_partition_is_copied() {
    let (router, engine) = emulator();
    let (stored_id, _) = seed_fpga_image(&engine, "a-stored-afi");

    for (case, source_region) in REGIONS_OF_THE_PARTITION {
        let (status, body) = copy(&router, &stored_id, source_region).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let copied_id = element(&body, "fpgaImageId").unwrap_or_default();
        assert!(
            is_in_a_published_id_form(&copied_id) && copied_id != stored_id,
            "case {case:?}: the copy is a new AFI of a published id form, got {copied_id:?} \
             in {body}"
        );

        // Read the copy back through the implemented describe, so the success is backed by
        // state a later caller sees rather than by this one response.
        let params = indexed("FpgaImageId", &[copied_id.as_str()]);
        let (status, body) =
            super::ec2_query::call(&router, REGION, "DescribeFpgaImages", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 reading {copied_id:?} back, got {status} with \
             body {body}"
        );
        let read_back = element(&body, "fpgaImageId").unwrap_or_default();
        assert_eq!(
            read_back, copied_id,
            "case {case:?}: expected the describe to report {copied_id:?}, got \
             {read_back:?} in {body}"
        );
    }
}

/// The emulator the suite drives, with the shared engine beside it.
fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}
