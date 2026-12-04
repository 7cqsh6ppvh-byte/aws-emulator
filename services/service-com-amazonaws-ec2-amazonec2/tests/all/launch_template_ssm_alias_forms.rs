// SPDX-License-Identifier: CC0-1.0

//! WHICH `ImageId` VALUES A LAUNCH TEMPLATE WRITER TAKES when the value names a Systems
//! Manager parameter instead of an AMI, driven over the wire the service speaks (`ec2Query`,
//! an `application/x-www-form-urlencoded` POST answered with XML — README.md / OPERATIONS.md
//! "Wire protocol") through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: a launch template writer RESOLVES the reference as it stores it. A
//! reference this account resolves an AMI for is taken, and what is STORED is the reference
//! itself — "the Systems Manager parameter will resolve to an AMI ID ON LAUNCH"
//! (`RequestLaunchTemplateData$ImageId`), so every reader of the version still reports the
//! parameter and every launch resolves it again. A reference nothing resolves names no image a
//! launch from that template could ever run, so the WRITE is refused as the invalid ALIAS it
//! is — `SsmInvalidParameter`, whose fixed sentence names the reference the request wrote —
//! and nothing is created. Both writers — `CreateLaunchTemplate` and
//! `CreateLaunchTemplateVersion` — apply it, so the two cannot disagree about which values a
//! stored version may carry.
//!
//! The rows are the alias forms that member documents — a public parameter, a parameter name
//! of the account's own, that name with a version number or with a label, and the parameter
//! ARN of a parameter shared from another account in each of those three shapes
//! (`smithy_query(query="doc",shape="RequestLaunchTemplateData",member="ImageId")`) — each
//! with the outcome the rule gives it, beside a name in the published namespace that this
//! account's catalog carries no image under. Each row is a distinct input along what the rule
//! generalises over (which form the value takes, and whether anything resolves it), so no row
//! is the specification; the published name every row is compared against comes out of the
//! store the handlers read rather than being written here.
//!
//! This emulator mounts Amazon EC2 ALONE here, so the only parameters a launch can resolve are
//! the ones this service itself publishes into Parameter Store — the published image catalog.
//! `core/router/tests/all/launch_template_ssm_parameter_image.rs` is where a parameter of the
//! account's OWN, in each of these forms, is created through the service that owns parameters
//! and resolved by the writer and the launch.
//!
//! `launch_template_published_ssm_alias` owns the whole published catalog as rows of the
//! create's acceptance, and `launch_from_ssm_image_alias` owns what a LAUNCH does with each
//! value; this suite owns the forms a writer takes and what it does with each of them.

use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, FIRST_LAUNCH_TEMPLATE_VERSION,
    SSM_IMAGE_ALIAS_PREFIX,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code, error_message};

/// The Region every call here is signed for. A launch template carries no Region member, so
/// the Region only selects the ec2Query envelope — and it is the Region of the parameter ARN
/// the shared-parameter rows carry.
const REGION: &str = "us-east-1";

/// The instance type every template here names, beside the `ImageId` under test.
const INSTANCE_TYPE: &str = "t3.micro";

/// A parameter name of the caller's OWN namespace: "to reference a parameter stored in the
/// same account: `resolve:ssm:parameter-name`". Nothing publishes it, so the account resolves
/// no AMI for it.
const OWN_PARAMETER: &str = "/team/golden/image-id";

/// A name in the PUBLISHED namespace (`Image$PublicSsmParameterName`: "under the
/// `aws/service/` namespace") that the catalog carries no image under.
const UNPUBLISHED_PARAMETER: &str = "/aws/service/ami-amazon-linux-latest/no-such-build";

/// The version number a `parameter-name:version-number` row pins.
const PARAMETER_VERSION: &str = "3";

/// The label a `parameter-name:label` row names.
const PARAMETER_LABEL: &str = "released";

/// The class EC2 refuses an `ImageId` alias it can resolve no AMI for with, and the fixed text
/// of that refusal — written out here as the service states them
/// (`ec2::state`'s `SSM_INVALID_PARAMETER` / `INVALID_SSM_ALIASES_PREFIX`), so this suite
/// checks AWS's own wording rather than the constants the crate carries.
const INVALID_ALIAS_CODE: &str = "SsmInvalidParameter";
const INVALID_ALIASES_PREFIX: &str = "The following aliases are invalid: ";

/// One ec2Query call through the shared harness.
async fn api(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One `LaunchTemplateData.<member>` parameter.
fn data(member: &str, value: impl Into<String>) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// The `resolve:ssm:` value naming `parameter`.
fn alias(parameter: &str) -> String {
    format!("{SSM_IMAGE_ALIAS_PREFIX}{parameter}")
}

/// The ARN of a Systems Manager parameter, as the one canonical ARN builder of this
/// workspace writes it ([`engine::emulator_arn`]).
fn parameter_arn(parameter: &str) -> String {
    engine::emulator_arn("ssm", REGION, &format!("parameter{parameter}"))
}

/// The first public parameter name this account's published catalog resolves — read out of
/// the store the handlers read, so the row is the service's own catalog rather than a copy of
/// it — and the id of the AMI it names.
fn published_parameter(engine: &engine::InMemoryEngine) -> (String, String) {
    engine
        .state::<Ec2State>()
        .lock()
        .public_ssm_parameter_image_ids(engine::emulator_account_id())
        .into_iter()
        .next()
        .expect("the published image catalog must carry a parameter name")
}

/// One row: what it names, the `ImageId` the request carries, and whether the parameters this
/// emulator resolves carry the one it names — which is what decides the WRITE's outcome, and
/// the LAUNCH's after it.
struct Form {
    case: String,
    submitted: String,
    resolved: bool,
}

/// Every alias form a launch template writer is asked for, with the outcome the rule gives it.
///
/// `published` is the one name read out of the store, so the published-parameter row cannot
/// drift from the catalog.
fn alias_forms(published: &str) -> Vec<Form> {
    let arn = parameter_arn(OWN_PARAMETER);
    let row = |case: &str, submitted: String, resolved: bool| Form {
        case: case.to_string(),
        submitted,
        resolved,
    };
    vec![
        row(
            "a public parameter the catalog resolves",
            alias(published),
            true,
        ),
        row(
            "a public parameter name the catalog resolves nothing for",
            alias(UNPUBLISHED_PARAMETER),
            false,
        ),
        row(
            "a parameter name of the account's own",
            alias(OWN_PARAMETER),
            false,
        ),
        row(
            "that name with a version number",
            alias(&format!("{OWN_PARAMETER}:{PARAMETER_VERSION}")),
            false,
        ),
        row(
            "that name with a label",
            alias(&format!("{OWN_PARAMETER}:{PARAMETER_LABEL}")),
            false,
        ),
        row(
            "the ARN of a parameter shared from another account",
            alias(&arn),
            false,
        ),
        row(
            "that ARN with a version number",
            alias(&format!("{arn}:{PARAMETER_VERSION}")),
            false,
        ),
        row(
            "that ARN with a label",
            alias(&format!("{arn}:{PARAMETER_LABEL}")),
            false,
        ),
    ]
}

/// The `ImageId` the STORE holds for `version` of the template `launch_template_id` — the
/// value as the writer wrote it, read where every later reader of the template sees it.
fn stored_image_id(
    engine: &engine::InMemoryEngine,
    launch_template_id: &str,
    version: i64,
) -> Option<String> {
    engine
        .state::<Ec2State>()
        .lock()
        .launch_templates
        .get(launch_template_id)
        .and_then(|record| record.versions.get(&version))
        .and_then(|stored| stored.data.image_id.clone())
}

/// The `imageId` `DescribeLaunchTemplateVersions` reports for every version of a template,
/// with no `ResolveAlias`: "if false, and if a Systems Manager parameter is specified for
/// `ImageId`, the parameter is displayed in the response for `imageId`. Default: false".
async fn described_image_ids(
    case: &str,
    router: &MultiServiceRouter,
    launch_template_id: &str,
) -> Vec<String> {
    let (status, body) = api(
        router,
        "DescribeLaunchTemplateVersions",
        &[p("LaunchTemplateId", launch_template_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeLaunchTemplateVersions, got {status} \
         with body {body}"
    );
    elements(&body, "imageId")
}

/// Assert a refused reference: the class EC2 answers for one it can resolve no AMI for, and the
/// sentence naming the REFERENCE the value carried.
fn assert_refused(case: &str, submitted: &str, status: u16, body: &str) {
    assert_eq!(
        (status, error_code(body)),
        (400, INVALID_ALIAS_CODE.to_string()),
        "case {case:?} ({submitted}): expected {INVALID_ALIAS_CODE}, got {status} with body \
         {body}"
    );
    let reference = submitted
        .strip_prefix(SSM_IMAGE_ALIAS_PREFIX)
        .unwrap_or(submitted);
    let expected = format!("{INVALID_ALIASES_PREFIX}{reference}");
    assert_eq!(
        error_message(body),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        error_message(body)
    );
}

/// The number of launch templates the account holds, read out of the store the handlers write.
fn templates_held(engine: &engine::InMemoryEngine) -> usize {
    engine.state::<Ec2State>().lock().launch_templates.len()
}

/// RULE: `CreateLaunchTemplate` resolves the reference as it stores it — a form this account
/// resolves is taken, 200 with the launch template it stored, whose only version is both its
/// default and its latest and keeps the value exactly as submitted; a form nothing resolves is
/// refused `SsmInvalidParameter` naming the reference, and no template is created.
#[tokio::test]
async fn a_create_takes_a_reference_that_resolves_and_refuses_one_that_does_not() {
    let (router, engine) = super::ec2_query::emulator();
    let (published, _) = published_parameter(&engine);
    let first_version = FIRST_LAUNCH_TEMPLATE_VERSION.to_string();

    for (index, form) in alias_forms(&published).iter().enumerate() {
        let Form {
            case,
            submitted,
            resolved,
        } = form;
        let name = format!("alias.form.{index}");
        let held_before = templates_held(&engine);
        let (status, body) = api(
            &router,
            "CreateLaunchTemplate",
            &[
                p("LaunchTemplateName", name.clone()),
                data("ImageId", submitted.clone()),
                data("InstanceType", INSTANCE_TYPE),
            ],
        )
        .await;

        if !*resolved {
            assert_refused(case, submitted, status, &body);
            assert_eq!(
                templates_held(&engine),
                held_before,
                "case {case:?}: a refused create must store no template at all"
            );
            // And the name it asked for resolves nothing, so a reader of that name answers
            // the launch template's own not-found refusal.
            let (status, body) = api(
                &router,
                "DescribeLaunchTemplates",
                &[p("LaunchTemplateName.1", name.clone())],
            )
            .await;
            assert_eq!(
                (status, error_code(&body)),
                (400, "InvalidLaunchTemplateName.NotFoundException".to_string()),
                "case {case:?}: expected the name to resolve no template, got {status} with \
                 body {body}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?} ({submitted}): expected HTTP 200 from CreateLaunchTemplate, got \
             {status} with body {body}"
        );
        assert_eq!(
            templates_held(&engine),
            held_before + 1,
            "case {case:?}: the create must store exactly one more template"
        );
        let launch_template_id = element(&body, "launchTemplateId").unwrap_or_else(|| {
            panic!("case {case:?}: expected a <launchTemplateId>, got {body}")
        });
        assert_eq!(
            (
                element(&body, "launchTemplateName"),
                element(&body, "defaultVersionNumber"),
                element(&body, "latestVersionNumber"),
            ),
            (
                Some(name.clone()),
                Some(first_version.clone()),
                Some(first_version.clone()),
            ),
            "case {case:?}: expected the stored template's name and its one version, got {body}"
        );

        let held = stored_image_id(&engine, &launch_template_id, FIRST_LAUNCH_TEMPLATE_VERSION);
        assert_eq!(
            held.as_deref(),
            Some(submitted.as_str()),
            "case {case:?}: expected the stored version to hold {submitted:?} unresolved, got \
             {held:?}"
        );
        let reported = described_image_ids(case, &router, &launch_template_id).await;
        assert_eq!(
            reported,
            vec![submitted.clone()],
            "case {case:?}: expected the version to report {submitted:?}, got {reported:?}"
        );
    }
}

/// The same rule for the OTHER writer: `CreateLaunchTemplateVersion` takes the forms the
/// account resolves, storing each exactly as submitted, and refuses the rest — leaving the
/// template with the versions it already had, so the two writers cannot disagree about which
/// value a stored version may carry.
#[tokio::test]
async fn a_version_create_takes_the_same_forms_the_create_takes() {
    let (router, engine) = super::ec2_query::emulator();
    let (published, _) = published_parameter(&engine);

    // One template to hold the versions, created from a literal AMI id so the forms under
    // test are what the versions add.
    let (status, body) = api(
        &router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", "alias.form.versions"),
            data("ImageId", "ami-0123456789abcdef0"),
            data("InstanceType", INSTANCE_TYPE),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the template holding the versions must be created, got {status} with body {body}"
    );
    let launch_template_id = element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("no <launchTemplateId> in {body}"));

    // The versions are "numbered in the order in which they are created"
    // (`CreateLaunchTemplateVersion`), so each row the writer TAKES takes the next number and
    // a row it refuses takes none.
    let mut next_number = FIRST_LAUNCH_TEMPLATE_VERSION;
    let mut stored_values: Vec<String> = Vec::new();
    for form in alias_forms(&published).iter() {
        let Form {
            case,
            submitted,
            resolved,
        } = form;
        let (status, body) = api(
            &router,
            "CreateLaunchTemplateVersion",
            &[
                p("LaunchTemplateId", launch_template_id.clone()),
                data("ImageId", submitted.clone()),
                data("InstanceType", INSTANCE_TYPE),
            ],
        )
        .await;

        if !*resolved {
            assert_refused(case, submitted, status, &body);
            let reported = described_image_ids(case, &router, &launch_template_id).await;
            assert_eq!(
                reported.len(),
                usize::try_from(next_number).unwrap_or_default(),
                "case {case:?}: a refused version create must store nothing, got {reported:?}"
            );
            continue;
        }

        next_number += 1;
        assert_eq!(
            status, 200,
            "case {case:?} ({submitted}): expected HTTP 200 from \
             CreateLaunchTemplateVersion, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "versionNumber"),
            Some(next_number.to_string()),
            "case {case:?}: expected version {next_number}, got {body}"
        );
        assert_eq!(
            element(&body, "imageId").as_deref(),
            Some(submitted.as_str()),
            "case {case:?}: expected the created version to report {submitted:?}, got {body}"
        );
        let held = stored_image_id(&engine, &launch_template_id, next_number);
        assert_eq!(
            held.as_deref(),
            Some(submitted.as_str()),
            "case {case:?}: expected the stored version to hold {submitted:?} unresolved, got \
             {held:?}"
        );
        stored_values.push(submitted.clone());
    }

    // Every version the rows created reads back with its own value, none of them resolved.
    let reported = described_image_ids("every version", &router, &launch_template_id).await;
    for submitted in &stored_values {
        assert!(
            reported.contains(submitted),
            "expected {submitted:?} among the versions described, got {reported:?}"
        );
    }
}

/// RULE, second half: the reference a STORED version carries is read by the LAUNCH as well —
/// the template the writer took launches from the AMI its reference resolves, and the template
/// itself stays exactly as it was stored.
#[tokio::test]
async fn the_launch_resolves_the_reference_the_template_stored() {
    let (router, engine) = super::ec2_query::emulator();
    let (published, published_image) = published_parameter(&engine);
    // An instance runs the machine code its AMI holds, so a version that will really launch
    // names a type whose architecture is that of the AMI the parameter resolves to.
    let instance_type = super::ec2_query::launch_type_for_image(
        &router,
        REGION,
        "the stored version's launch",
        &published_image,
    )
    .await
    .first()
    .map(|(_, instance_type)| instance_type.clone())
    .unwrap_or_else(|| INSTANCE_TYPE.to_string());

    for (index, form) in alias_forms(&published)
        .iter()
        .filter(|form| form.resolved)
        .enumerate()
    {
        let Form { case, submitted, .. } = form;
        let (status, body) = api(
            &router,
            "CreateLaunchTemplate",
            &[
                p("LaunchTemplateName", format!("alias.launch.{index}")),
                data("ImageId", submitted.clone()),
                data("InstanceType", instance_type.clone()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the create must be served, got {status} with body {body}"
        );
        let launch_template_id = element(&body, "launchTemplateId")
            .unwrap_or_else(|| panic!("case {case:?}: expected a <launchTemplateId>, got {body}"));

        let (status, launched) = api(
            &router,
            "RunInstances",
            &[
                p("LaunchTemplate.LaunchTemplateId", launch_template_id.clone()),
                p("MinCount", "1"),
                p("MaxCount", "1"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from RunInstances, got {status} with body \
             {launched}"
        );
        assert_eq!(
            element(&launched, "imageId").as_deref(),
            Some(published_image.as_str()),
            "case {case:?}: expected the launch to run from {published_image}, got {launched}"
        );

        // The template is untouched by the launch: the value it stored is still the one
        // submitted, read back through the describe.
        let reported = described_image_ids(case, &router, &launch_template_id).await;
        assert_eq!(
            reported,
            vec![submitted.clone()],
            "case {case:?}: expected the stored version to still report {submitted:?}, got \
             {reported:?}"
        );
    }
}
