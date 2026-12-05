// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal `CreateStoreImageTask` answers a request it cannot carry out, driven over the
//! wire the service actually speaks — `ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! RULE: EC2's long id form is an OBFUSCATED identifier the service decodes before it resolves
//! anything, and the identifiers it could have issued are the ones its own mints' RUNS of that
//! space cover — the counter every other kind of resource is numbered from, and the AMI mint's
//! own run from the first identifier it allots to the highest it has reached. So a value in the
//! printed long form whose identifier lies OUTSIDE those runs — above the AMI run's top, or in
//! the gap between the counter and the first identifier the AMI mint allots — is a value this
//! service never issued to anything and is no AMI id: `InvalidAMIID.Malformed`, "The image ID
//! '<id>' is malformed", answered before any image is looked up. An identifier INSIDE the run,
//! and the retired short form — which carries no identifier to decode at all — are read as AMI
//! ids and looked up, so one the account can see no image for is `InvalidAMIID.NotFound`, "The
//! image id '[<id>]' does not exist". A member the request sent EMPTY is a fact of the request
//! and is answered before either value is read: EC2's `MissingParameter`.
//!
//! This service's model declares no error shapes — its `ec2Query` protocol reports an untyped
//! `Code`/`Message` pair — so the two classes and their wording are recorded behaviour, pinned
//! for this operation by `ec2-image-store-restore-error-paths#task#1` (a fabricated long-form
//! id, answered `InvalidAMIID.Malformed`) and by
//! `ec2-image-tasks-and-usage-report-invalid-input-errors#task#3` (a short-form id, answered
//! `InvalidAMIID.NotFound`).
//!
//! The rows differ along what the rule generalises over: where in the identifier space the id
//! sits (far above the run, well below the first identifier the mint allots, one identifier
//! below it, inside the run, and no identifier at all), and which member the request left
//! empty.
//!
//! Nothing here asserts a value this emulator invented: the identifier inside the run is
//! derived from the id the store itself allotted the image this suite registers, and every
//! expected message is built from the id the request sent.

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec};
use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_query::{call, element, error_code, error_message};

/// The Region every call here is signed for. A store task carries no Region member, so the
/// Region only selects the ec2Query envelope.
const REGION: &str = "us-west-2";

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// A bucket name inside every one of Amazon S3's general purpose naming rules, so no row here
/// is answered for its storage location.
const WELL_FORMED_BUCKET: &str = "my-stored-amis";

/// The name of the image this suite registers, so the store has a run of its own identifier
/// space and one id that really resolves.
const STORED_IMAGE_NAME: &str = "store-task-screened-image";

/// A long-form id far ABOVE the run this store's mint climbs: every digit of the identifier
/// set.
const ABOVE_THE_RUN: &str = "ami-0ffffffffffffffff";

/// A long-form id BELOW the first identifier the AMI mint ever allots, its leading digits
/// zero, and clear of the counter every other kind of resource is numbered from.
const BELOW_THE_RUN: &str = "ami-00000000beef01234";

/// The same, at the boundary: the identifier one below the first the AMI mint allots — that
/// first identifier being 2^40, so this is 2^40 - 1, ten set hexadecimal digits.
const ONE_BELOW_THE_RUN: &str = "ami-0000000ffffffffff";

/// A value in the retired SHORT id form, which carries no identifier to decode.
const SHORT_FORM: &str = "ami-12345678";

/// The codes this suite tells apart.
const MALFORMED: &str = "InvalidAMIID.Malformed";
const NOT_FOUND: &str = "InvalidAMIID.NotFound";
const MISSING_PARAMETER: &str = "MissingParameter";

/// EC2's sentence for a value the strict image validator cannot read.
fn malformed_message(image_id: &str) -> String {
    format!("The image ID '{image_id}' is malformed")
}

/// EC2's sentence for a readable id the account can see no image for.
fn not_found_message(image_id: &str) -> String {
    format!("The image id '[{image_id}]' does not exist")
}

/// Register one AMI of the calling account the way a register operation would, and answer the
/// id the store allotted it.
fn registered_image(engine: &engine::InMemoryEngine) -> String {
    engine.state::<Ec2State>().lock().insert_image(ImageSpec {
        name: STORED_IMAGE_NAME.to_string(),
        ..ImageSpec::default()
    })
}

/// An id whose identifier is INSIDE the run the mint has reached and which no image carries:
/// the identifier one below the registered image's.
///
/// Sound by the mint's own spacing — every identifier it allots is a multiple of
/// `ec2::state::IMAGE_IDENTIFIER_SPACING` above the one before it, so the value just below an
/// allotted identifier was allotted to nothing — and it stays inside the run, being below the
/// highest identifier spent and above the first one the mint allots.
fn inside_the_run(image_id: &str) -> String {
    let suffix = image_id
        .strip_prefix("ami-")
        .unwrap_or_else(|| panic!("setup: expected an AMI id, got {image_id:?}"));
    let identifier = u64::from_str_radix(suffix, 16)
        .unwrap_or_else(|_| panic!("setup: expected a long-form identifier in {image_id:?}"));
    // The value just below an allotted identifier was allotted to nothing, because the mint
    // spaces what it allots by more than one.
    const { assert!(ec2::state::IMAGE_IDENTIFIER_SPACING > 1) };
    format!("ami-{:017x}", identifier.saturating_sub(1))
}

/// One row: the case, the `ImageId` the request carries, and the refusal it is due.
struct Row {
    case: &'static str,
    image_id: String,
    code: &'static str,
    message: String,
}

/// The AMI id screen tells a value this service never issued from an image that is simply not
/// there.
#[tokio::test]
async fn an_id_outside_the_mints_run_is_told_from_an_image_that_is_absent() {
    let (router, engine) = super::ec2_query::emulator();
    let image_id = registered_image(&engine);
    let unused_inside_the_run = inside_the_run(&image_id);

    let rows = vec![
        Row {
            case: "an identifier far above the run the mint climbs",
            image_id: ABOVE_THE_RUN.to_string(),
            code: MALFORMED,
            message: malformed_message(ABOVE_THE_RUN),
        },
        Row {
            case: "an identifier well below the first one the mint allots",
            image_id: BELOW_THE_RUN.to_string(),
            code: MALFORMED,
            message: malformed_message(BELOW_THE_RUN),
        },
        Row {
            case: "the identifier one below the first one the mint allots",
            image_id: ONE_BELOW_THE_RUN.to_string(),
            code: MALFORMED,
            message: malformed_message(ONE_BELOW_THE_RUN),
        },
        Row {
            case: "an identifier inside the run that no image carries",
            image_id: unused_inside_the_run.clone(),
            code: NOT_FOUND,
            message: not_found_message(&unused_inside_the_run),
        },
        Row {
            case: "the retired short form, which carries no identifier to decode",
            image_id: SHORT_FORM.to_string(),
            code: NOT_FOUND,
            message: not_found_message(SHORT_FORM),
        },
    ];

    for row in &rows {
        let case = row.case;
        let (status, body) = call(
            &router,
            REGION,
            "CreateStoreImageTask",
            &[
                p("ImageId", row.image_id.as_str()),
                p("Bucket", WELL_FORMED_BUCKET),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, row.code,
            "case {case:?}: expected the code {:?}, got {code:?} in body {body}",
            row.code
        );
        let message = error_message(&body);
        assert_eq!(
            message, row.message,
            "case {case:?}: expected the message {:?}, got {message:?} in body {body}",
            row.message
        );
    }

    // The screen refuses nothing the store can resolve: the image it registered is stored, and
    // the task reports the object key the service derives for that AMI.
    let (status, body) = call(
        &router,
        REGION,
        "CreateStoreImageTask",
        &[
            p("ImageId", image_id.as_str()),
            p("Bucket", WELL_FORMED_BUCKET),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the AMI the store holds\": expected HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "objectKey").as_deref(),
        Some(format!("{image_id}{}", ec2::state::STORE_IMAGE_OBJECT_KEY_SUFFIX).as_str()),
        "case \"the AMI the store holds\": expected the object key the service derives for the \
         AMI, got {body}"
    );
}

/// A member the request sent EMPTY is answered before either value is read.
#[tokio::test]
async fn an_empty_member_is_answered_before_either_value_is_read() {
    let (router, engine) = super::ec2_query::emulator();
    let image_id = registered_image(&engine);

    // The rows differ along which member is empty and what the OTHER member carries: an empty
    // value is the answer whatever the value beside it would have been refused for.
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "an empty ImageId beside a bucket name the rules admit",
            vec![p("ImageId", ""), p("Bucket", WELL_FORMED_BUCKET)],
        ),
        (
            "an empty ImageId beside an empty Bucket",
            vec![p("ImageId", ""), p("Bucket", "")],
        ),
        (
            "an empty Bucket beside an AMI that resolves",
            vec![p("ImageId", image_id.as_str()), p("Bucket", "")],
        ),
        (
            "an empty Bucket beside an id outside the mint's run",
            vec![p("ImageId", BELOW_THE_RUN), p("Bucket", "")],
        ),
    ];
    for (case, params) in &rows {
        let (status, body) = call(&router, REGION, "CreateStoreImageTask", params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, MISSING_PARAMETER,
            "case {case:?}: expected the code {MISSING_PARAMETER:?}, got {code:?} in body \
             {body}"
        );
    }
}
