// SPDX-License-Identifier: CC0-1.0

//! WHAT A LAUNCH-TEMPLATE WRITE MAY NAME AS ITS IMAGE, and what it may not.
//!
//! The RULE pinned here: **`RequestLaunchTemplateData$ImageId` carries "the ID of the AMI" or,
//! "alternatively, … a Systems Manager parameter … [which] will resolve to an AMI ID on
//! launch", so a launch-template write stores a value printed in one of those two forms and
//! refuses one printed in neither — HTTP 400 `InvalidAMIID.Malformed`, "The image ID '<the
//! value sent>' is not valid. The expected format is ami-xxxxxxxx or ami-xxxxxxxxxxxxxxxxx."
//! — creating nothing, so the NAME such a request asked for is still free afterwards and the
//! id the write that does succeed under it mints is the id every later read of that template
//! reports.**
//!
//! Everything a LAUNCH requires of these parameters is a launch-time rule and no part of the
//! write: a network-interface entry that carries no `DeviceIndex` is stored and reported,
//! since "if you create a launch template that includes secondary network interfaces but not a
//! primary network interface, then you must add a primary network interface as a launch
//! parameter when you launch an instance from the template" (`$NetworkInterfaces`) — the launch
//! that cannot place such a set is what refuses it.
//!
//! The rows differ along what each half of the rule generalises over: WHICH documented form an
//! accepted value is printed in (the short AMI id, the long one, a parameter reference), what
//! else the parameters carry beside it (a network interface with no device index, two of them,
//! security groups inside the interface, no image at all), and HOW a refused value fails to be
//! either form (no suffix, a suffix of the wrong length, one that is not hexadecimal, one in
//! upper case, another resource kind's id, a bare prefix, text that is no id at all).

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code, error_message};

/// The Region every call here is signed for: a launch template carries no Region member, so
/// the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// The error code EC2 answers a value it cannot read as an AMI id with, written out rather
/// than imported so a wrong constant in the implementation cannot make this suite pass.
const MALFORMED_CODE: &str = "InvalidAMIID.Malformed";

/// The code a launch-template name that resolves no template is refused with, which is how
/// this suite asks whether a refused create stored anything.
const NAME_NOT_FOUND_CODE: &str = "InvalidLaunchTemplateName.NotFoundException";

/// A public Systems Manager parameter this account resolves an AMI under — one of the names
/// Amazon publishes its Amazon Linux images as
/// ([`ec2::state::PUBLIC_SSM_PARAMETER_ALIASES`], the table that records them beside the
/// images they name), so the reference below is a form this emulator really resolves rather
/// than one written here.
fn published_parameter() -> String {
    ec2::state::PUBLIC_SSM_PARAMETER_ALIASES
        .first()
        .map(|(alias, _published_as)| (*alias).to_string())
        .expect("the published image catalog must publish at least one parameter name")
}

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One `LaunchTemplateData.<member>` parameter.
fn data(member: &str, value: impl Into<String>) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// One ec2Query call through the shared harness.
async fn api(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// The sentence a launch-template write refuses `image_id` with, as AWS words it: fixed text
/// around the value the request sent.
fn malformed_message(image_id: &str) -> String {
    format!(
        "The image ID '{image_id}' is not valid. The expected format is ami-xxxxxxxx or \
         ami-xxxxxxxxxxxxxxxxx."
    )
}

/// The launch-template id `DescribeLaunchTemplates` reports for the template named `name`, or
/// the error code it refuses the read with when the name resolves nothing.
async fn described_id(router: &MultiServiceRouter, name: &str) -> Result<String, String> {
    let (status, body) = api(
        router,
        "DescribeLaunchTemplates",
        &[p("LaunchTemplateName.1", name)],
    )
    .await;
    if status != 200 {
        return Err(error_code(&body));
    }
    Ok(element(&body, "launchTemplateId").unwrap_or_default())
}

/// The `imageId` of every version `DescribeLaunchTemplateVersions` reports for the template
/// `launch_template_id`, in the order it reports them.
async fn described_image_ids(router: &MultiServiceRouter, launch_template_id: &str) -> Vec<String> {
    let (status, body) = api(
        router,
        "DescribeLaunchTemplateVersions",
        &[p("LaunchTemplateId", launch_template_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "reading the versions of {launch_template_id} must answer 200, got {status} with \
         body {body}"
    );
    elements(&body, "imageId")
}

/// How many versions the template `launch_template_id` holds, as its own reader reports.
async fn described_version_count(router: &MultiServiceRouter, launch_template_id: &str) -> usize {
    let (status, body) = api(
        router,
        "DescribeLaunchTemplateVersions",
        &[p("LaunchTemplateId", launch_template_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "reading the versions of {launch_template_id} must answer 200, got {status} with \
         body {body}"
    );
    elements(&body, "versionNumber").len()
}

/// Every value printed in NEITHER documented form, each with the way it fails to be one.
///
/// The forms themselves come from the refusal's own sentence — an AMI id is printed as `ami-`
/// and eight or seventeen lowercase hexadecimal digits — and from `$ImageId`'s documented
/// `resolve:ssm:` reference, so each row is a value outside both.
fn values_of_no_documented_form() -> Vec<(&'static str, String)> {
    vec![
        ("no suffix at all", "ami-".to_string()),
        ("a suffix of seven digits", "ami-0123456".to_string()),
        (
            "a suffix of sixteen digits",
            "ami-0123456789abcdef".to_string(),
        ),
        (
            "a suffix that is not hexadecimal",
            "ami-0zzzzzzz".to_string(),
        ),
        (
            "a suffix in upper case",
            "ami-0123456789ABCDEF0".to_string(),
        ),
        ("another resource kind's id", "i-00000000".to_string()),
        ("a bare parameter prefix", "resolve:ssm:".to_string()),
        ("text that is no id at all", "latest-build".to_string()),
        (
            "an id with text around it",
            "ami-00000000000000001/snapshot".to_string(),
        ),
    ]
}

/// One row of the accepted table: what the case is, the `ImageId` the launch parameters carry
/// (absent when the row names no image at all), and the further launch parameters beside it.
type AcceptedRow = (&'static str, Option<String>, Vec<(String, String)>);

/// RULE, first half: a write whose `ImageId` is printed in either documented form — or which
/// names no image at all — is CREATED, whatever else its launch parameters carry, and the id
/// it mints is the id every later read of that template reports.
#[tokio::test]
async fn a_launch_template_write_stores_an_image_printed_in_either_documented_form() {
    let (router, _engine) = super::ec2_query::emulator();
    let parameter_reference = format!("resolve:ssm:{}", published_parameter());

    // (case, the `ImageId` the data carries, the further launch parameters it carries)
    let rows: Vec<AcceptedRow> = vec![
        (
            "the short AMI id form",
            Some("ami-00000001".to_string()),
            Vec::new(),
        ),
        (
            "the long AMI id form",
            Some("ami-00000000000000001".to_string()),
            vec![data("InstanceType", "t3.micro")],
        ),
        (
            "a long id of every hexadecimal digit",
            Some("ami-0abcdef1234567890".to_string()),
            Vec::new(),
        ),
        (
            "a Systems Manager parameter reference",
            Some(parameter_reference.clone()),
            vec![data("InstanceType", "t3.micro")],
        ),
        (
            // The launch-time rule a template is NOT held to: an interface that names no
            // device index is stored and reported, and the launch that cannot place the set
            // is what refuses it.
            "a network interface carrying the public-ip flag and no device index",
            Some("ami-00000000000000002".to_string()),
            vec![
                data("NetworkInterface.1.AssociatePublicIpAddress", "true"),
                data("NetworkInterface.1.Groups.1", "sg-00000000000000001"),
            ],
        ),
        (
            "two network interfaces, neither naming a device index",
            Some("ami-00000000000000003".to_string()),
            vec![
                data("NetworkInterface.1.AssociatePublicIpAddress", "true"),
                data("NetworkInterface.2.SubnetId", "subnet-00000000000000001"),
            ],
        ),
        (
            "no image at all",
            None,
            vec![data("InstanceType", "t3.micro")],
        ),
        (
            "an image parameter carrying no text",
            Some(String::new()),
            vec![data("InstanceType", "t3.micro")],
        ),
    ];

    for (index, (case, image_id, extra)) in rows.iter().enumerate() {
        let name = format!("image.form.{index}");
        let mut params = vec![p("LaunchTemplateName", name.clone())];
        if let Some(image_id) = image_id {
            params.push(data("ImageId", image_id.clone()));
        }
        params.extend(extra.iter().cloned());

        let (status, body) = api(&router, "CreateLaunchTemplate", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to answer 200, got {status} with body {body}"
        );
        let created = element(&body, "launchTemplateId").unwrap_or_default();
        assert!(
            !created.is_empty(),
            "case {case:?}: expected the create to report a launch template id, got body {body}"
        );

        // The id the create minted is the one the template reads back as: a client that holds
        // it can correlate the two.
        let read_back = described_id(&router, &name).await;
        assert_eq!(
            read_back,
            Ok(created.clone()),
            "case {case:?}: expected the describe to report the created id {created:?}, got \
             {read_back:?}"
        );

        // And the image the version holds is the value the request sent, as sent — a field
        // carrying no text included, since a launch template is the set of launch parameters
        // its client gave it.
        let stored = described_image_ids(&router, &created).await;
        let expected: Vec<String> = image_id.clone().into_iter().collect();
        assert_eq!(
            stored, expected,
            "case {case:?}: expected the version to report the image {expected:?}, got \
             {stored:?}"
        );
    }
}

/// RULE, second half: a write whose `ImageId` is printed in NEITHER form is refused
/// `InvalidAMIID.Malformed` in AWS's sentence, creates nothing — so the name it asked for is
/// still free, and the id the create that then succeeds under that name mints is the id the
/// describe reports.
#[tokio::test]
async fn a_launch_template_write_refuses_an_image_of_no_documented_form_and_creates_nothing() {
    let (router, _engine) = super::ec2_query::emulator();

    for (index, (case, image_id)) in values_of_no_documented_form().iter().enumerate() {
        let name = format!("image.refused.{index}");
        let (status, body) = api(
            &router,
            "CreateLaunchTemplate",
            &[
                p("LaunchTemplateName", name.clone()),
                data("ImageId", image_id.clone()),
                data("InstanceType", "t3.micro"),
            ],
        )
        .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, MALFORMED_CODE.to_string()),
            "case {case:?}: expected HTTP 400 {MALFORMED_CODE} for the image {image_id:?}, got \
             {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            malformed_message(image_id),
            "case {case:?}: expected the refusal to read {:?}, got body {body}",
            malformed_message(image_id)
        );

        // Nothing was created: the name resolves no template at all.
        let read_back = described_id(&router, &name).await;
        assert_eq!(
            read_back,
            Err(NAME_NOT_FOUND_CODE.to_string()),
            "case {case:?}: expected the name {name:?} to resolve no template, got {read_back:?}"
        );

        // And the name is still FREE: the corrected create takes it, and its id is the one the
        // describe reports — the identity a client that holds the created id relies on.
        let (status, body) = api(
            &router,
            "CreateLaunchTemplate",
            &[
                p("LaunchTemplateName", name.clone()),
                data("ImageId", "ami-00000000000000001"),
                data("InstanceType", "t3.micro"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the corrected create under {name:?} to answer 200, got \
             {status} with body {body}"
        );
        let created = element(&body, "launchTemplateId").unwrap_or_default();
        let read_back = described_id(&router, &name).await;
        assert_eq!(
            read_back,
            Ok(created.clone()),
            "case {case:?}: expected the describe to report the corrected create's id \
             {created:?}, got {read_back:?}"
        );
    }
}

/// The same screen on the OTHER launch-template writer: a new VERSION of a template is held to
/// it too, so neither writer can store a launch parameter the other refuses.
#[tokio::test]
async fn a_launch_template_version_is_screened_for_the_same_image_forms() {
    let (router, _engine) = super::ec2_query::emulator();
    let name = "image.form.versions";
    let (status, body) = api(
        &router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            data("ImageId", "ami-00000000000000001"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the template this suite versions must be created, got {status} with body {body}"
    );
    let launch_template_id = element(&body, "launchTemplateId").unwrap_or_default();

    for (case, image_id) in values_of_no_documented_form() {
        let (status, body) = api(
            &router,
            "CreateLaunchTemplateVersion",
            &[
                p("LaunchTemplateId", launch_template_id.clone()),
                data("ImageId", image_id.clone()),
            ],
        )
        .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, MALFORMED_CODE.to_string()),
            "case {case:?}: expected HTTP 400 {MALFORMED_CODE} from the version write for \
             {image_id:?}, got {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            malformed_message(&image_id),
            "case {case:?}: expected the refusal to read {:?}, got body {body}",
            malformed_message(&image_id)
        );
        let held = described_version_count(&router, &launch_template_id).await;
        assert_eq!(
            held, 1,
            "case {case:?}: a refused version must store nothing, so the template must still \
             hold one version, got {held}"
        );
    }

    // And a value printed in a documented form IS stored as the next version.
    let (status, body) = api(
        &router,
        "CreateLaunchTemplateVersion",
        &[
            p("LaunchTemplateId", launch_template_id.clone()),
            data("ImageId", "ami-00000002"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "a version naming an image of the short id form must be created, got {status} with \
         body {body}"
    );
    // Newest version first, the order this template's own reader reports its versions in.
    let stored = described_image_ids(&router, &launch_template_id).await;
    assert_eq!(
        stored,
        vec![
            "ami-00000002".to_string(),
            "ami-00000000000000001".to_string()
        ],
        "expected both versions to report the image each was written with, got {stored:?}"
    );
}
