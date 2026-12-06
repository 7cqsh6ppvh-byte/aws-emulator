// SPDX-License-Identifier: CC0-1.0

//! The platform word the PUBLISHED AMI CATALOG reports, and the families it publishes one
//! Windows build of — end to end over the ec2Query wire through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rule under test: AN IMAGE'S PLATFORM IS THE LOWER-CASE WORD ITS OWN MEMBER PUBLISHES.
//! "This value is set to `windows` for Windows AMIs; otherwise, it is blank"
//! (`Image$Platform`, `smithy_query(query="doc", shape="Image", member="Platform")`), so a
//! Windows build reports exactly that token — the one every "is this a Windows node"
//! derivation compares against — and a build of any other operating system reports no
//! platform at all. The instance launched from such a build reports the same word ("this
//! value is `windows` for Windows instances; otherwise, it is empty", `Instance$Platform`),
//! and the `platform` filter of both reads answers off that value, with the spelling the
//! modelled `PlatformValues` enum carries accepted beside it so a caller that took the word
//! off the model still finds the same images.
//!
//! The rows span what the rule generalises over rather than the one family a Windows
//! derivation is usually written against: EVERY Windows build the catalog publishes — four
//! Windows Server releases, both installation options Amazon publishes a base image for, and
//! the NitroTPM-preconfigured builds — each discovered through `DescribeImages` rather than
//! by id, beside the non-Windows builds of the same catalog as the contrast. The second test
//! asserts the POPULATION of the `ami-windows-latest` alias namespace: every Windows build
//! carries the public parameter name its own family is published under, which is what a
//! client that cannot hardcode a Windows AMI id enumerates.

use std::collections::BTreeSet;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, filters, indexed};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call of this suite is signed for; the image catalog is per account.
const REGION: &str = "us-west-2";

/// The word a Windows AMI reports for `Image$Platform`, written out here rather than taken
/// from the crate: the LITERAL is the requirement, being the token every client-side Windows
/// predicate compares against.
const REPORTED_WINDOWS: &str = "windows";

/// The spelling the modelled `PlatformValues` enum carries for that same platform, which a
/// `platform` filter accepts beside the reported one.
const MODELLED_WINDOWS: &str = "Windows";

/// The namespace Amazon publishes its Windows AMI aliases under
/// (`Image$PublicSsmParameterName`).
const WINDOWS_NAMESPACE: &str = "/aws/service/ami-windows-latest";

/// One image row of a `DescribeImages` response: the members this suite reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Image {
    image_id: String,
    name: String,
    platform: Option<String>,
    platform_details: Option<String>,
    parameter: Option<String>,
}

/// Every image a `DescribeImages` body reports.
fn images(case: &str, body: &str) -> Vec<Image> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "imageId").is_some())
        .map(|node| Image {
            image_id: child_text(node, "imageId").unwrap_or_default(),
            name: child_text(node, "name").unwrap_or_default(),
            platform: child_text(node, "platform"),
            platform_details: child_text(node, "platformDetails"),
            parameter: child_text(node, "publicSsmParameterName"),
        })
        .collect()
}

/// One `DescribeImages` call that must be served, as the images it reported.
async fn described(case: &str, router: &MultiServiceRouter, params: &[Param]) -> Vec<Image> {
    let (status, body) = call(router, REGION, "DescribeImages", params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeImages, got {status} with body {body}"
    );
    images(case, &body)
}

/// The whole published catalog, as the images Amazon owns.
async fn catalog(case: &str, router: &MultiServiceRouter) -> Vec<Image> {
    described(case, router, &indexed("Owner", &["amazon"])).await
}

/// Launch one instance from `image_id` and answer its id, naming an instance type whose
/// architecture is that image's own.
async fn launch(router: &MultiServiceRouter, case: &str, image_id: &str) -> String {
    let mut params = vec![
        param("ImageId", image_id),
        param("MinCount", "1"),
        param("MaxCount", "1"),
    ];
    params.extend(super::ec2_query::launch_type_for_image(router, REGION, case, image_id).await);
    let (status, body) = call(router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must launch, got {status} with body {body}"
    );
    super::ec2_query::element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must mint an instance: {body}"))
}

/// The platform `DescribeInstances` reports for `instance_id` — `None` when the instance
/// reports no such member.
async fn instance_platform(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> Option<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &indexed("InstanceId", &[instance_id]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must answer, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let instance = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && child(*node, "instanceId").is_some()
                && child(*node, "instanceState").is_some()
        })
        .unwrap_or_else(|| panic!("case {case:?}: no instance in {body}"));
    child_text(instance, "platform")
}

/// Every Windows build of the catalog reports the lower-case word its member publishes, every
/// other build reports none, and the instance launched from a build reports the same word.
#[tokio::test]
async fn every_published_build_reports_the_platform_word_its_member_publishes() {
    let (router, _engine) = super::ec2_query::emulator();
    let catalog = catalog("the published catalog", &router).await;
    assert!(
        catalog.len() > 10,
        "the catalog must publish a set of builds to read the rule over, got {catalog:?}"
    );

    // The rows: every build the catalog publishes. A build is a WINDOWS one when the billing
    // platform details AWS publishes it with name that operating system — read off the image
    // itself rather than from a list of names here, so a family added later is a row too.
    let mut windows_rows = 0_usize;
    let mut other_rows = 0_usize;
    for image in &catalog {
        let case = image.name.clone();
        let windows = image
            .platform_details
            .as_deref()
            .is_some_and(|details| details.contains("Windows"));
        let expected = if windows { Some(REPORTED_WINDOWS) } else { None };
        assert_eq!(
            image.platform.as_deref(),
            expected,
            "case {case:?}: expected the image platform {expected:?}, got {:?}",
            image.platform
        );
        if windows {
            windows_rows += 1;
        } else {
            other_rows += 1;
        }
    }
    assert!(
        windows_rows >= 8 && other_rows > 0,
        "the rows must span the Windows families and the builds that are not Windows, got \
         {windows_rows} Windows and {other_rows} other builds"
    );

    // An instance launched from a build reports the same word, and one launched from a build
    // that carries no platform reports none. Two rows per operating system: a Windows release
    // in each installation option, and a build of another operating system.
    let windows: Vec<&Image> = catalog
        .iter()
        .filter(|image| image.platform.as_deref() == Some(REPORTED_WINDOWS))
        .collect();
    let others: Vec<&Image> = catalog
        .iter()
        .filter(|image| image.platform.is_none())
        .collect();
    let launched: Vec<(&Image, Option<&str>)> = windows
        .iter()
        .take(3)
        .map(|image| (*image, Some(REPORTED_WINDOWS)))
        .chain(others.iter().take(2).map(|image| (*image, None)))
        .collect();
    for (image, expected) in launched {
        let case = format!("an instance of {:?}", image.name);
        let instance_id = launch(&router, &case, &image.image_id).await;
        let reported = instance_platform(&router, &case, &instance_id).await;
        assert_eq!(
            reported.as_deref(),
            expected,
            "case {case:?}: expected the instance platform {expected:?}, got {reported:?}"
        );
    }
}

/// The `platform` filter answers off the value the image reports, and the spelling the
/// modelled enum carries selects the same set; a platform no build reports selects none.
#[tokio::test]
async fn the_platform_filter_selects_the_windows_builds_under_either_spelling() {
    let (router, _engine) = super::ec2_query::emulator();
    let catalog = catalog("the published catalog", &router).await;
    let expected: BTreeSet<String> = catalog
        .iter()
        .filter(|image| image.platform.as_deref() == Some(REPORTED_WINDOWS))
        .map(|image| image.image_id.clone())
        .collect();
    assert!(
        !expected.is_empty(),
        "the catalog must publish a Windows build for the filter to select"
    );

    // (the value the filter carries, the ids it must select)
    let rows: [(&str, &BTreeSet<String>); 2] =
        [(REPORTED_WINDOWS, &expected), (MODELLED_WINDOWS, &expected)];
    for (value, wanted) in rows {
        let case = format!("the platform filter spelled {value:?}");
        let selected: BTreeSet<String> = described(
            &case,
            &router,
            &{
                let mut params = indexed("Owner", &["amazon"]);
                params.extend(filters(&[("platform", &[value])]));
                params
            },
        )
        .await
        .into_iter()
        .map(|image| image.image_id)
        .collect();
        assert_eq!(
            &selected, wanted,
            "case {case:?}: expected the Windows builds {wanted:?}, got {selected:?}"
        );
    }

    // A platform no build of the catalog reports selects nothing, which is an answer rather
    // than a refusal — the "otherwise, it is blank" half read through the filter.
    for value in ["linux", "Linux", "WINDOWS"] {
        let case = format!("the platform filter spelled {value:?}");
        let selected = described(
            &case,
            &router,
            &{
                let mut params = indexed("Owner", &["amazon"]);
                params.extend(filters(&[("platform", &[value])]));
                params
            },
        )
        .await;
        assert!(
            selected.is_empty(),
            "case {case:?}: expected no image, got {selected:?}"
        );
    }
}

/// Every Windows build the catalog publishes carries the public parameter name of its own
/// family, so the alias namespace a client enumerates resolves to a Windows image.
#[tokio::test]
async fn every_windows_family_publishes_the_parameter_its_build_is_named_under() {
    let (router, _engine) = super::ec2_query::emulator();
    let catalog = catalog("the published catalog", &router).await;

    let mut families: BTreeSet<String> = BTreeSet::new();
    for image in catalog
        .iter()
        .filter(|image| image.platform.as_deref() == Some(REPORTED_WINDOWS))
    {
        let case = image.name.clone();
        let parameter = image.parameter.clone().unwrap_or_else(|| {
            panic!("case {case:?}: a published Windows build names its own parameter: {image:?}")
        });
        let leaf = parameter.strip_prefix(&format!("{WINDOWS_NAMESPACE}/")).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a parameter under {WINDOWS_NAMESPACE}, got \
                 {parameter:?}"
            )
        });
        // The family is the build's own name with the build date dropped out of it, which is
        // what makes the alias resolve to the newest build of that family.
        assert!(
            image.name.starts_with(leaf),
            "case {case:?}: expected the name to open with the family {leaf:?}, got {:?}",
            image.name
        );
        assert!(
            families.insert(leaf.to_string()),
            "case {case:?}: one parameter names one family, and {leaf:?} came twice"
        );
    }

    // The namespace's population: a parameter per release Amazon publishes a base image of,
    // in both installation options — read as the families the catalog publishes rather than
    // as a list of names, with the releases and the options it has to span asserted.
    assert!(
        families.len() >= 8,
        "expected a parameter per published Windows family, got {families:?}"
    );
    for release in ["2025", "2022", "2019", "2016"] {
        for option in ["Full", "Core"] {
            let wanted = format!("Windows_Server-{release}-English-{option}-Base");
            assert!(
                families.contains(&wanted),
                "case {wanted:?}: the namespace must publish that family, got {families:?}"
            );
        }
    }

    // And the `public-ssm-parameter-name` filter selects exactly those builds, which is how a
    // client reads the whole namespace in one call.
    let case = "the ami-windows-latest namespace";
    let selected: BTreeSet<String> = described(
        case,
        &router,
        &filters(&[("public-ssm-parameter-name", &[&format!("{WINDOWS_NAMESPACE}/*")])]),
    )
    .await
    .into_iter()
    .map(|image| image.name)
    .collect();
    let windows: BTreeSet<String> = catalog
        .iter()
        .filter(|image| image.platform.as_deref() == Some(REPORTED_WINDOWS))
        .map(|image| image.name.clone())
        .collect();
    assert_eq!(
        selected, windows,
        "case {case:?}: expected the Windows builds {windows:?}, got {selected:?}"
    );
}

/// The crate's own constant for the member is that same word, so nothing that writes an
/// image's platform can write a second spelling of it.
#[test]
fn the_stored_platform_word_is_the_one_the_member_publishes() {
    assert_eq!(
        ec2::state::IMAGE_PLATFORM_WINDOWS, REPORTED_WINDOWS,
        "an image's platform is the lower-case word its member publishes"
    );
    assert_eq!(
        ec2::state::INSTANCE_PLATFORM_WINDOWS,
        ec2::state::IMAGE_PLATFORM_WINDOWS,
        "an instance and the image it was launched from report one platform word"
    );
}
