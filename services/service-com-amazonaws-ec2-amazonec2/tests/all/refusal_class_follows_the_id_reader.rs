// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal class an EC2 resource identifier earns, driven over the wire the service
//! actually speaks (`ec2Query`, through the shared [`super::ec2_query`] harness).
//!
//! The rule under test: the class follows what the service can READ, never what the store
//! happens to hold. A value an id kind's reader cannot read is refused with that kind's
//! `Invalid<Kind>.Malformed` BEFORE anything is looked up, and EVERY value it can read is
//! looked up and answered the resource's `Invalid<Kind>.NotFound` — so the two classes tell a
//! caller "fix the value you sent" from "that resource is not here", which is the branch a
//! retry takes. Every operation that resolves an id of one kind applies that kind's ONE
//! reader, so no two of them classify the same value differently.
//!
//! WHICH values a kind's reader can read is a fact of the KIND, recorded with it, and the three
//! kinds below differ:
//!
//! * an Amazon FPGA Image id and a network interface ATTACHMENT id are DECODED — EC2's long id
//!   form is an obfuscated identifier the service reads back before it resolves anything — so a
//!   long-form value no issue of that kind ever produced cannot be decoded and is unreadable,
//!   while the retired SHORT form carries no identifier to decode and an identifier the service
//!   DID issue stays readable after its resource is gone;
//! * an EBS VOLUME id is read by its PRINTED form alone, so every value of that form — a
//!   long-form identifier above this process's own mint included — is looked up and reported
//!   absent.
//!
//! Each table row is a distinct input along what the rule generalises over: the id KIND, the
//! OPERATION resolving it (two per kind where two of them act on one named resource), which
//! published id FORM the value takes (8 and 17 hexadecimal digits), the WAY a value falls
//! outside what the reader reads (another kind's prefix, a width EC2 does not issue, a digit
//! outside hexadecimal, upper case, the prefix alone, the all-zero placeholder), and whether
//! the id is one this service ISSUED whose resource has since gone. No row is the
//! specification, and every code and sentence is written out here rather than read from the
//! service.

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, NETWORK_INTERFACE_ATTACHMENT_ID_PREFIX};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The status EC2 answers both refusal classes with.
const REFUSAL: u16 = 400;

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One `action` call signed for the Region the suite works in.
async fn api(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// Which half of the rule a row is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Half {
    /// The service cannot READ the value: the kind's malformed class, before any lookup.
    Unreadable,
    /// The service CAN read it and the account holds no such resource: the not-found class.
    Absent,
}

/// Assert `action` answers `expected_code` and `expected_message` for one row.
async fn assert_refusal(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
    expected_code: &str,
    expected_message: &str,
) {
    let (status, body) = api(router, action, params).await;
    assert_eq!(
        status, REFUSAL,
        "case {case:?} on {action}: expected HTTP {REFUSAL}, got {status} with body {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, expected_code,
        "case {case:?} on {action}: expected the code {expected_code:?}, got {code:?} in {body}"
    );
    let message = error_message(&body);
    assert_eq!(
        message, expected_message,
        "case {case:?} on {action}: expected the message {expected_message:?}, got {message:?}"
    );
}

// ---------------------------------------------------------------------------
// The Amazon FPGA Image id kind: DECODED before any lookup
// ---------------------------------------------------------------------------

/// `(case, the value, the half it is due)` for an AFI id no AFI of the account is stored under.
fn fpga_image_rows() -> [(&'static str, &'static str, Half); 8] {
    [
        (
            "a hand-written long-form identifier no issue of this kind produced",
            "afi-0123456789abcdef0",
            Half::Unreadable,
        ),
        (
            "another hand-written long-form identifier",
            "afi-0fedcba987654321f",
            Half::Unreadable,
        ),
        (
            "a long form whose leading digit no issued id carries",
            "afi-9876543210fedcba9",
            Half::Unreadable,
        ),
        ("the all-zero placeholder", "afi-00000000000000000", Half::Unreadable),
        ("another resource kind's prefix", "ami-0123456789abcdef0", Half::Unreadable),
        ("a digit outside hexadecimal", "afi-0123456g", Half::Unreadable),
        ("the short id form", "afi-01234567", Half::Absent),
        ("a short id of the highest digits", "afi-ffffffff", Half::Absent),
    ]
}

/// RULE over the AFI id kind: the copy of an AFI and the delete of one are two operations that
/// ACT on one named AFI, so both apply the kind's one reader — a value they cannot decode is
/// `InvalidFpgaImageID.Malformed` with the kind's `Image ID '<id>' is invalid.`, and the short
/// form they CAN read is `InvalidFpgaImageID.NotFound` with `Image ID '<id>' not found.`.
#[tokio::test]
async fn the_fpga_image_id_kind_is_read_the_same_way_by_every_operation_that_acts_on_one() {
    let (router, _engine) = super::ec2_query::emulator();

    for (case, fpga_image_id, half) in fpga_image_rows() {
        let (code, message) = match half {
            Half::Unreadable => (
                "InvalidFpgaImageID.Malformed",
                format!("Image ID '{fpga_image_id}' is invalid."),
            ),
            Half::Absent => (
                "InvalidFpgaImageID.NotFound",
                format!("Image ID '{fpga_image_id}' not found."),
            ),
        };
        for action in ["CopyFpgaImage", "DeleteFpgaImage"] {
            let params = if action == "CopyFpgaImage" {
                vec![
                    p("SourceFpgaImageId", fpga_image_id),
                    p("SourceRegion", REGION),
                ]
            } else {
                vec![p("FpgaImageId", fpga_image_id)]
            };
            assert_refusal(&router, case, action, &params, code, &message).await;
        }
    }
}

// ---------------------------------------------------------------------------
// The network interface attachment id kind: DECODED before any lookup
// ---------------------------------------------------------------------------

/// RULE over the attachment id kind: `DetachNetworkInterface` refuses a value it cannot decode
/// with `InvalidNetworkInterfaceAttachmentId.Malformed` and the id-agnostic `Invalid id:
/// "<value>"` sentence, before anything is looked up, and reports every value it CAN read —
/// the retired short form, the all-zero placeholder, and an identifier this service's mint HAS
/// handed out — as the attachment that is not there, `InvalidAttachmentID.NotFound` with `The
/// interface attachment '<id>' does not exist.`.
#[tokio::test]
async fn the_attachment_id_kind_tells_a_value_it_cannot_decode_from_an_attachment_that_is_gone() {
    let (router, engine) = super::ec2_query::emulator();

    // An identifier the mint HAS handed out, taken from the store's own mint rather than
    // written here: no interface holds an attachment under it, so it is the not-found half of
    // the rule for a value the service could have issued.
    let issued = {
        let state = engine.state::<Ec2State>();
        let mut store = state.lock();
        store.next_id(NETWORK_INTERFACE_ATTACHMENT_ID_PREFIX)
    };

    let rows: Vec<(&str, String, Half)> = vec![
        (
            "a hand-written long-form identifier no mint of this store handed out",
            "eni-attach-0123456789abcdef0".to_string(),
            Half::Unreadable,
        ),
        (
            "another hand-written long-form identifier",
            "eni-attach-0fedcba987654321f".to_string(),
            Half::Unreadable,
        ),
        (
            "a long form whose leading digit no issued id carries",
            "eni-attach-1234567890abcdef0".to_string(),
            Half::Unreadable,
        ),
        (
            "a digit outside hexadecimal",
            "eni-attach-0123456g".to_string(),
            Half::Unreadable,
        ),
        (
            "another resource kind's prefix",
            "eni-0123456789abcdef0".to_string(),
            Half::Unreadable,
        ),
        ("the prefix alone", "eni-attach-".to_string(), Half::Unreadable),
        (
            "an identifier this service's mint has handed out",
            issued,
            Half::Absent,
        ),
        (
            "the all-zero placeholder",
            "eni-attach-00000000000000000".to_string(),
            Half::Absent,
        ),
        (
            "the retired short id form",
            "eni-attach-0a1b2c3d".to_string(),
            Half::Absent,
        ),
    ];

    for (case, attachment_id, half) in rows {
        let (code, message) = match half {
            Half::Unreadable => (
                "InvalidNetworkInterfaceAttachmentId.Malformed",
                format!("Invalid id: \"{attachment_id}\""),
            ),
            Half::Absent => (
                "InvalidAttachmentID.NotFound",
                format!("The interface attachment '{attachment_id}' does not exist."),
            ),
        };
        assert_refusal(
            &router,
            case,
            "DetachNetworkInterface",
            &[p("AttachmentId", &attachment_id)],
            code,
            &message,
        )
        .await;
    }
}

// ---------------------------------------------------------------------------
// The EBS volume id kind: read by its PRINTED form alone
// ---------------------------------------------------------------------------

/// The zone a volume is created into: the Region's first, read off the service's own catalog.
fn first_zone() -> String {
    ec2::state::availability_zones_in_region(REGION)[0]
        .zone_name
        .clone()
}

/// RULE over the volume id kind: every value of the PRINTED volume-id form is looked up, so one
/// the account holds no volume under — in either published width, with an identifier above this
/// process's own mint, and the id of a volume the account DELETED — is `InvalidVolume.NotFound`
/// with `The volume '<id>' does not exist.`, whichever operation resolves it; only a value
/// outside that form is the malformed class, in the sentence the asking operation words it with.
#[tokio::test]
async fn the_volume_id_kind_reports_every_readable_id_absent_rather_than_malformed() {
    let (router, _engine) = super::ec2_query::emulator();

    // A volume the account created and DELETED: an id this service issued whose volume is gone.
    let created = api(
        &router,
        "CreateVolume",
        &[
            p("AvailabilityZone", first_zone()),
            p("VolumeType", "gp3"),
            p("Size", "8"),
        ],
    )
    .await;
    assert_eq!(
        created.0, 200,
        "the volume under test must be created, got {} with body {}",
        created.0, created.1
    );
    let withdrawn = element(&created.1, "volumeId")
        .unwrap_or_else(|| panic!("CreateVolume must report the volume it minted: {}", created.1));
    let (status, body) = api(&router, "DeleteVolume", &[p("VolumeId", &withdrawn)]).await;
    assert_eq!(
        status, 200,
        "the volume under test must be deletable, got {status} with body {body}"
    );

    let absent: Vec<(&str, String)> = vec![
        (
            "a long-form id of the printed form the mint has not reached",
            "vol-0123456789abcdef0".to_string(),
        ),
        (
            "another long-form id of the printed form",
            "vol-0b40dcc22096bb199".to_string(),
        ),
        (
            "the retired short id form",
            "vol-0a1b2c3d".to_string(),
        ),
        (
            "the id of a volume the account deleted",
            withdrawn.clone(),
        ),
    ];
    for (case, volume_id) in &absent {
        let message = format!("The volume '{volume_id}' does not exist.");
        assert_refusal(
            &router,
            case,
            "CreateSnapshot",
            &[p("VolumeId", volume_id)],
            "InvalidVolume.NotFound",
            &message,
        )
        .await;
        // The same reading from another operation that acts on one named volume, so the class
        // belongs to the id kind and not to the asking handler.
        assert_refusal(
            &router,
            case,
            "DeleteVolume",
            &[p("VolumeId", volume_id)],
            "InvalidVolume.NotFound",
            &message,
        )
        .await;
    }

    // Outside the printed form: the malformed class, which each operation words its own way —
    // `CreateSnapshot` at its parameter layer, `DeleteVolume` in the volume kind's sentence.
    let unreadable: [(&str, &str); 6] = [
        ("the all-zero placeholder", "vol-00000000000000000"),
        (
            "a long form whose leading digit no issued id carries",
            "vol-1234567890abcdef0",
        ),
        ("a digit outside hexadecimal", "vol-0123456g"),
        ("a width EC2 does not issue", "vol-0123456789"),
        ("another resource kind's prefix", "snap-0123456789abcdef0"),
        ("a value that is no volume id at all", "not-a-volume"),
    ];
    for (case, volume_id) in unreadable {
        assert_refusal(
            &router,
            case,
            "CreateSnapshot",
            &[p("VolumeId", volume_id)],
            "InvalidVolumeID.Malformed",
            &format!("Value ( {volume_id} ) for parameter VOLUME is invalid. "),
        )
        .await;
        assert_refusal(
            &router,
            case,
            "DeleteVolume",
            &[p("VolumeId", volume_id)],
            "InvalidVolumeID.Malformed",
            &format!("The volume ID '{volume_id}' is malformed"),
        )
        .await;
    }
}
