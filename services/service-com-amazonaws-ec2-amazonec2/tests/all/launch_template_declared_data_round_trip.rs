// SPDX-License-Identifier: CC0-1.0

//! The launch parameters a launch template version reports, as against the ones its writer
//! declared.
//!
//! RULE: a launch template version reports the launch parameters it was written with, member
//! for member — a member the writer declared comes back carrying the value it was given, and
//! a member the writer left out is not reported at all. The reported shape
//! (`LaunchTemplateVersion$LaunchTemplateData`, a `ResponseLaunchTemplateData`) is the mirror
//! of the `RequestLaunchTemplateData` the writer sent
//! (`smithy_query(query="shape",shape="ResponseLaunchTemplateData")`), so the set of members
//! reported is exactly the set declared: nothing is dropped, and no default, no state of an
//! option set and no value of another version is invented beside them.
//!
//! Both writers of launch parameters are driven — `CreateLaunchTemplate` and
//! `CreateLaunchTemplateVersion` — and every stored version is read back through
//! `DescribeLaunchTemplateVersions`, the projection a client reads, as well as off the
//! write's own answer, so neither reader may report the version its own way.
//!
//! The rows span what the rule generalises over: WHICH members are declared (an option set
//! alone, user data alone, the two together, members of neither), the TYPE of each declared
//! member (text, enum word, boolean, integer, a list, a nested structure), the FORM of its
//! value (both words of an IMDS option, a boolean both ways, the published bounds of the hop
//! limit) and the SIZE of the payload (a short script and a four-kilobyte one).

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::element;
use super::wire::{child, document};

/// The Region every call here is signed for: a launch template carries no Region member, so
/// the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// The version number a create stores, read off the crate's own definition of it rather than
/// written down here.
const FIRST_VERSION: i64 = ec2::state::FIRST_LAUNCH_TEMPLATE_VERSION;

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

/// One `LaunchTemplateData.<member>` request parameter.
fn data(member: &str, value: impl Into<String>) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// One expected reported member: the dotted path of the element inside `launchTemplateData`,
/// and the text it carries.
fn reported(path: &str, value: impl Into<String>) -> (String, String) {
    (path.to_string(), value.into())
}

/// Base64 text standing for `groups` repetitions of `aaa` — the form user data is carried in
/// ("you must provide base64-encoded text", `RequestLaunchTemplateData$UserData`), at a size
/// a row chooses.
fn base64_payload(groups: usize) -> String {
    "YWFh".repeat(groups)
}

/// One row: which launch parameters a writer declares, and the members a reader must report
/// for that version — all of them, and only them.
struct Row {
    case: &'static str,
    declared: Vec<(String, String)>,
    reported: Vec<(String, String)>,
}

/// The rows the rule is asserted over. The first is the class the reported client exercises
/// (IMDSv2 metadata options and user data, with every other member left out); the rest differ
/// along which members are declared, their types, their value forms and their sizes.
fn rows() -> Vec<Row> {
    let script = "IyEvYmluL2Jhc2gKZWNobyBoZWxsbwo=";
    let long_payload = base64_payload(1024);
    vec![
        Row {
            case: "IMDSv2 required with a hop limit, and user data, with every other member \
                   left out",
            declared: vec![
                data("MetadataOptions.HttpTokens", "required"),
                data("MetadataOptions.HttpPutResponseHopLimit", "2"),
                data("UserData", script),
            ],
            reported: vec![
                reported("userData", script),
                reported("metadataOptions.httpTokens", "required"),
                reported("metadataOptions.httpPutResponseHopLimit", "2"),
            ],
        },
        Row {
            case: "IMDSv2 optional at the hop limit's published floor, with metadata tags, \
                   and no user data",
            declared: vec![
                data("MetadataOptions.HttpTokens", "optional"),
                // "Possible values: Integers from 1 to 64"
                // (`LaunchTemplateInstanceMetadataOptionsRequest$HttpPutResponseHopLimit`):
                // this row takes the floor, the next one the ceiling.
                data("MetadataOptions.HttpPutResponseHopLimit", "1"),
                data("MetadataOptions.InstanceMetadataTags", "enabled"),
            ],
            reported: vec![
                reported("metadataOptions.httpTokens", "optional"),
                reported("metadataOptions.httpPutResponseHopLimit", "1"),
                reported("metadataOptions.instanceMetadataTags", "enabled"),
            ],
        },
        Row {
            case: "every metadata option, the hop limit at its published ceiling",
            declared: vec![
                data("MetadataOptions.HttpTokens", "required"),
                data("MetadataOptions.HttpPutResponseHopLimit", "64"),
                data("MetadataOptions.HttpEndpoint", "enabled"),
                data("MetadataOptions.HttpProtocolIpv6", "enabled"),
                data("MetadataOptions.InstanceMetadataTags", "disabled"),
            ],
            reported: vec![
                reported("metadataOptions.httpTokens", "required"),
                reported("metadataOptions.httpPutResponseHopLimit", "64"),
                reported("metadataOptions.httpEndpoint", "enabled"),
                reported("metadataOptions.httpProtocolIpv6", "enabled"),
                reported("metadataOptions.instanceMetadataTags", "disabled"),
            ],
        },
        Row {
            case: "the HTTP metadata endpoint turned off, and nothing else",
            declared: vec![data("MetadataOptions.HttpEndpoint", "disabled")],
            reported: vec![reported("metadataOptions.httpEndpoint", "disabled")],
        },
        Row {
            case: "user data alone, four kilobytes of it",
            declared: vec![data("UserData", long_payload.clone())],
            reported: vec![reported("userData", long_payload)],
        },
        Row {
            case: "members of neither option set: an image, a type, two security group ids, \
                   monitoring off and EBS optimization off",
            declared: vec![
                data("ImageId", "ami-00000000000000001"),
                data("InstanceType", "t3.micro"),
                data("SecurityGroupId.1", "sg-00000000000000001"),
                data("SecurityGroupId.2", "sg-00000000000000002"),
                data("Monitoring.Enabled", "false"),
                data("EbsOptimized", "false"),
            ],
            reported: vec![
                reported("imageId", "ami-00000000000000001"),
                reported("instanceType", "t3.micro"),
                reported("securityGroupIdSet.item", "sg-00000000000000001"),
                reported("securityGroupIdSet.item", "sg-00000000000000002"),
                reported("monitoring.enabled", "false"),
                reported("ebsOptimized", "false"),
            ],
        },
        Row {
            case: "a boolean set true, an enum word and a nested block device mapping, \
                   beside IMDSv2",
            declared: vec![
                data("DisableApiStop", "true"),
                data("InstanceInitiatedShutdownBehavior", "terminate"),
                data("BlockDeviceMapping.1.DeviceName", "/dev/xvda"),
                data("BlockDeviceMapping.1.Ebs.VolumeSize", "8"),
                data("BlockDeviceMapping.1.Ebs.DeleteOnTermination", "true"),
                data("MetadataOptions.HttpTokens", "required"),
            ],
            reported: vec![
                reported("disableApiStop", "true"),
                reported("instanceInitiatedShutdownBehavior", "terminate"),
                reported("blockDeviceMappingSet.item.deviceName", "/dev/xvda"),
                reported("blockDeviceMappingSet.item.ebs.volumeSize", "8"),
                reported("blockDeviceMappingSet.item.ebs.deleteOnTermination", "true"),
                reported("metadataOptions.httpTokens", "required"),
            ],
        },
    ]
}

/// Every leaf element under `node`, as `(dotted path, text)` pairs — the members a reader
/// reports, read off the TREE so a member of a nested option set is told apart from a
/// same-named member of another.
fn leaves(node: roxmltree::Node<'_, '_>, prefix: &str, into: &mut Vec<(String, String)>) {
    for inner in node.children().filter(roxmltree::Node::is_element) {
        let name = inner.tag_name().name();
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        };
        if inner.children().any(|deeper| deeper.is_element()) {
            leaves(inner, &path, into);
        } else {
            into.push((path, inner.text().unwrap_or_default().to_string()));
        }
    }
}

/// The members the `launchTemplateData` of version `number` carries in `body`, sorted — the
/// rule is about which members are reported and what each one carries, not about the order
/// the envelope lists them in.
fn reported_data(case: &str, body: &str, number: i64) -> Vec<(String, String)> {
    let parsed = document(case, body);
    let version = parsed
        .descendants()
        .filter(|node| node.is_element())
        .find(|node| {
            child(*node, "versionNumber")
                .and_then(|inner| inner.text())
                .is_some_and(|text| text == number.to_string())
        })
        .unwrap_or_else(|| panic!("case {case:?}: no version {number} in {body}"));
    let launch_data = child(version, "launchTemplateData")
        .unwrap_or_else(|| panic!("case {case:?}: version {number} reports no data: {body}"));
    let mut found = Vec::new();
    leaves(launch_data, "", &mut found);
    found.sort();
    found
}

/// A row's expectation, in the order [`reported_data`] answers in.
fn expected_data(row: &Row) -> Vec<(String, String)> {
    let mut expected = row.reported.clone();
    expected.sort();
    expected
}

/// The id of the template a create stored, or a panic naming the case.
async fn create_template(
    case: &str,
    router: &MultiServiceRouter,
    name: &str,
    declared: &[(String, String)],
) -> String {
    let mut params = vec![p("LaunchTemplateName", name)];
    params.extend(declared.iter().cloned());
    let (status, body) = api(router, "CreateLaunchTemplate", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate must be served, got {status} with {body}"
    );
    element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the id it minted: {body}"))
}

/// The members `DescribeLaunchTemplateVersions` reports for ONE version of a template.
async fn described_data(
    case: &str,
    router: &MultiServiceRouter,
    launch_template_id: &str,
    number: i64,
) -> Vec<(String, String)> {
    let (status, body) = api(
        router,
        "DescribeLaunchTemplateVersions",
        &[
            p("LaunchTemplateId", launch_template_id),
            p("LaunchTemplateVersion.1", number.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLaunchTemplateVersions must be served, got {status} with {body}"
    );
    reported_data(case, &body, number)
}

/// Every declared member round-trips, and no member a writer left out is reported — through
/// either writer of launch parameters, off the write's own answer and off the read alike.
#[tokio::test]
async fn a_version_reports_the_parameters_it_was_written_with_and_only_those() {
    let (router, _engine) = super::ec2_query::emulator();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let expected = expected_data(row);

        // Writer 1: the create of a template, whose first version holds the row's parameters.
        let created = create_template(
            case,
            &router,
            &format!("declared.round-trip.{index}"),
            &row.declared,
        )
        .await;

        // Writer 2: a new version of a template whose first version declared ANOTHER
        // parameter. No `SourceVersion` is named, so the new version inherits nothing and
        // reports its own parameters alone.
        let base = create_template(
            case,
            &router,
            &format!("declared.round-trip.base.{index}"),
            &[data("KernelId", "aki-00000000000000001")],
        )
        .await;
        let mut version_params = vec![p("LaunchTemplateId", &base)];
        version_params.extend(row.declared.iter().cloned());
        let (status, body) = api(&router, "CreateLaunchTemplateVersion", &version_params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateLaunchTemplateVersion must be served, got {status} with {body}"
        );
        let next_version = FIRST_VERSION + 1;
        let answered = reported_data(case, &body, next_version);
        assert_eq!(
            answered, expected,
            "case {case:?}: the write's own answer must carry the declared members and no \
             others, got {answered:?}"
        );

        // Both stored versions, read back through the projection a client reads.
        for (label, launch_template_id, number) in [
            ("the first version of its own template", &created, FIRST_VERSION),
            ("a new version of another template", &base, next_version),
        ] {
            let read_back = described_data(case, &router, launch_template_id, number).await;
            assert_eq!(
                read_back, expected,
                "case {case:?} ({label}): expected exactly the declared members, got \
                 {read_back:?}"
            );
        }

        // The version the row did NOT write still reports its own one parameter: a write of
        // one version neither drops nor rewrites another's parameters.
        let first_of_base = described_data(case, &router, &base, FIRST_VERSION).await;
        assert_eq!(
            first_of_base,
            vec![reported("kernelId", "aki-00000000000000001")],
            "case {case:?}: the source template's first version must keep its own parameter, \
             got {first_of_base:?}"
        );
    }
}

/// A read reports no member of another VERSION of the same template: a version that declares
/// the IMDSv2 options and the user data, and one of the same template that declares one other
/// parameter, each report their own members alone.
#[tokio::test]
async fn one_version_reports_nothing_of_another_version_of_the_same_template() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "two versions of one template, declaring different members";
    let script = "IyEvYmluL3NoCmVjaG8gdHdvCg==";
    let first = vec![
        data("MetadataOptions.HttpTokens", "required"),
        data("MetadataOptions.HttpPutResponseHopLimit", "3"),
        data("UserData", script),
    ];
    let launch_template_id = create_template(case, &router, "declared.two.versions", &first).await;

    let (status, body) = api(
        &router,
        "CreateLaunchTemplateVersion",
        &[
            p("LaunchTemplateId", &launch_template_id),
            data("InstanceType", "m5.large"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion must be served, got {status} with {body}"
    );

    let (status, body) = api(
        &router,
        "DescribeLaunchTemplateVersions",
        &[p("LaunchTemplateId", &launch_template_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeLaunchTemplateVersions must be served, got {status} with {body}"
    );

    let declared_first = vec![
        reported("metadataOptions.httpPutResponseHopLimit", "3"),
        reported("metadataOptions.httpTokens", "required"),
        reported("userData", script),
    ];
    let first_reported = reported_data(case, &body, FIRST_VERSION);
    assert_eq!(
        first_reported, declared_first,
        "case {case:?}: the first version must report its own members alone, got \
         {first_reported:?}"
    );
    let second_reported = reported_data(case, &body, FIRST_VERSION + 1);
    assert_eq!(
        second_reported,
        vec![reported("instanceType", "m5.large")],
        "case {case:?}: the second version declared one parameter, so it reports one, got \
         {second_reported:?}"
    );
}
