// SPDX-License-Identifier: CC0-1.0

//! The ORDER `DescribeLaunchTemplateVersions` reports a template's versions in, and the
//! launch parameters each reported version carries — driven end to end over the wire the
//! service speaks (`ec2Query`) through the crate's shared [`super::ec2_query`] harness.
//!
//! The rules under test:
//!
//! 1. ONE RESPONSE CARRIES THE SELECTED VERSIONS IN DESCENDING `versionNumber` ORDER — the
//!    NEWEST version first — whatever order the request named them in, however many versions
//!    the template holds, and whichever way the page was cut: the token resumes the same
//!    order, so walking the pages reports every version once, newest first. A client that
//!    reads `launchTemplateVersionSet` positionally therefore resolves the same version the
//!    real service puts there (the recorded answers of this operation report a two-version
//!    template as `versionNumber` 2 and then 1);
//! 2. `defaultVersion` is true for EXACTLY the version the template's `DefaultVersionNumber`
//!    names — "indicates whether the version is the default version"
//!    (`LaunchTemplateVersion$DefaultVersion`) — wherever that version sits in the reported
//!    set and wherever the default has been moved to;
//! 3. EACH REPORTED VERSION ECHOES ITS OWN STORED LAUNCH PARAMETERS, member for member: a
//!    network interface specification reports back the security groups it was given
//!    (`Groups`, reported as `groupSet`) and its public-IP association
//!    (`AssociatePublicIpAddress`) beside the rest of the members
//!    `LaunchTemplateInstanceNetworkInterfaceSpecification` models, for the version that was
//!    created with them and not for another.
//!
//! Each row is a distinct input along what the rules generalise over — how many versions the
//! template holds, where its default sits, how the request selects versions (nothing, numbers
//! in either order, the aliases, a bound), what page size cuts the answer, which writer stored
//! the version, and which interface members that version carries — so the one recorded
//! request is a row rather than the specification.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, indexed};
use super::wire::{child, child_text, document, set_items};

/// The Region every call here is signed for. A launch template carries no Region member, so
/// the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// An AMI id of the right FORM for the launch parameters every row carries: a launch template
/// stores its parameters without resolving them, so which image it names is not the subject.
const SOME_AMI: &str = "ami-0123456789abcdef0";

/// The instance type version `n` of an ordering row carries, so a reported item is told apart
/// by its own launch parameters as well as by its number. Index 0 is version 1.
const INSTANCE_TYPES: [&str; 5] = ["t3.nano", "t3.micro", "t3.small", "t3.medium", "t3.large"];

/// A `(key, value)` request parameter.
fn p(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// One `LaunchTemplateData.<member>` parameter.
fn data(member: &str, value: &str) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// One call that has to succeed, as the body it answered.
async fn ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One version as a read reports it: its number and whether it is the template's default.
type ReportedVersion = (i64, bool);

/// Every version a `DescribeLaunchTemplateVersions` body carries, in the order the body
/// carries them. A reported version is the element with a `versionNumber` child of its own,
/// so nothing is read out of a shape that merely shares a member name.
fn reported_versions(case: &str, body: &str) -> Vec<ReportedVersion> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "versionNumber").is_some())
        .map(|node| {
            (
                child_text(node, "versionNumber")
                    .and_then(|number| number.parse::<i64>().ok())
                    .unwrap_or_default(),
                child_text(node, "defaultVersion").as_deref() == Some("true"),
            )
        })
        .collect()
}

/// The instance type each reported version carries, in the order the body carries them —
/// read so an ordering row proves the ITEM moved, not just the number inside it.
fn reported_instance_types(case: &str, body: &str) -> Vec<Option<String>> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "versionNumber").is_some())
        .map(|node| {
            child(node, "launchTemplateData")
                .and_then(|stored| child_text(stored, "instanceType"))
        })
        .collect()
}

/// `DescribeLaunchTemplateVersions` for one template, with `selection` as the extra
/// parameters that narrow it.
async fn describe(
    case: &str,
    router: &MultiServiceRouter,
    launch_template_id: &str,
    selection: &[(String, String)],
) -> String {
    let mut params = vec![p("LaunchTemplateId", launch_template_id)];
    params.extend(selection.iter().cloned());
    ok(case, router, "DescribeLaunchTemplateVersions", &params).await
}

/// One template named `name` holding `held` versions — version `n` carrying the instance type
/// of its own number — with its default version moved onto `default_version`. Answers its id.
async fn template_with_versions(
    case: &str,
    router: &MultiServiceRouter,
    name: &str,
    held: i64,
    default_version: i64,
) -> String {
    let body = ok(
        case,
        router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            data("ImageId", SOME_AMI),
            data("InstanceType", INSTANCE_TYPES[0]),
        ],
    )
    .await;
    let launch_template_id = element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the id it minted: {body}"));
    for number in 2..=held {
        let index = usize::try_from(number - 1).unwrap_or_default();
        ok(
            case,
            router,
            "CreateLaunchTemplateVersion",
            &[
                p("LaunchTemplateId", &launch_template_id),
                data("InstanceType", INSTANCE_TYPES[index]),
            ],
        )
        .await;
    }
    if default_version != 1 {
        ok(
            case,
            router,
            "ModifyLaunchTemplate",
            &[
                p("LaunchTemplateId", &launch_template_id),
                p("SetDefaultVersion", &default_version.to_string()),
            ],
        )
        .await;
    }
    launch_template_id
}

/// One ordering row: what it covers, how many versions the template holds, which version is
/// its default, how the request selects versions, and the version numbers the answer must
/// carry in that order.
struct OrderRow {
    case: &'static str,
    held: i64,
    default_version: i64,
    selection: Vec<(String, String)>,
    expected: Vec<i64>,
}

/// RULES 1 and 2: one response carries the selected versions in descending `versionNumber`
/// order — the newest first — and the `defaultVersion` flag sits on the template's own
/// default version wherever that is.
///
/// The rows differ along how many versions the template holds, where its default sits, and how
/// the request selects the versions it asks for — including numbers named oldest first, which
/// is the order a client could mistake for the reported one.
#[tokio::test]
async fn one_response_carries_the_versions_in_descending_version_number_order() {
    let (router, _engine) = super::ec2_query::emulator();
    // `Versions` reaches the wire under its xmlName, `LaunchTemplateVersion.N`.
    let versions = |values: &[&str]| indexed("LaunchTemplateVersion", values);

    let rows: Vec<OrderRow> = vec![
        OrderRow {
            case: "one version held, naming none",
            held: 1,
            default_version: 1,
            selection: Vec::new(),
            expected: vec![1],
        },
        OrderRow {
            case: "two versions held, naming none",
            held: 2,
            default_version: 1,
            selection: Vec::new(),
            expected: vec![2, 1],
        },
        OrderRow {
            case: "two versions held, the numbers named oldest first",
            held: 2,
            default_version: 2,
            selection: versions(&["1", "2"]),
            expected: vec![2, 1],
        },
        OrderRow {
            case: "three versions held, the default on the middle one",
            held: 3,
            default_version: 2,
            selection: Vec::new(),
            expected: vec![3, 2, 1],
        },
        OrderRow {
            case: "five versions held, three numbers named out of order",
            held: 5,
            default_version: 5,
            selection: versions(&["4", "1", "5"]),
            expected: vec![5, 4, 1],
        },
        OrderRow {
            case: "five versions held, both aliases at once",
            held: 5,
            default_version: 3,
            selection: versions(&["$Latest", "$Default"]),
            expected: vec![5, 3],
        },
        OrderRow {
            case: "five versions held, bounded below",
            held: 5,
            default_version: 4,
            selection: vec![p("MinVersion", "2")],
            expected: vec![5, 4, 3],
        },
        OrderRow {
            case: "five versions held, bounded above",
            held: 5,
            default_version: 1,
            selection: vec![p("MaxVersion", "3")],
            expected: vec![3, 2, 1],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let launch_template_id = template_with_versions(
            case,
            &router,
            &format!("order.row-{index}"),
            row.held,
            row.default_version,
        )
        .await;
        let body = describe(case, &router, &launch_template_id, &row.selection).await;

        let reported = reported_versions(case, &body);
        let expected: Vec<ReportedVersion> = row
            .expected
            .iter()
            .map(|number| (*number, *number == row.default_version))
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the (versionNumber, defaultVersion) set {expected:?} in \
             that order, got {reported:?} in body {body}"
        );

        // The ITEM moved with its number: each position carries the launch parameters of the
        // version reported there.
        let types = reported_instance_types(case, &body);
        let expected_types: Vec<Option<String>> = row
            .expected
            .iter()
            .map(|number| {
                INSTANCE_TYPES
                    .get(usize::try_from(number - 1).unwrap_or_default())
                    .map(|instance_type| (*instance_type).to_string())
            })
            .collect();
        assert_eq!(
            types, expected_types,
            "case {case:?}: expected the instance types {expected_types:?} in that order, got \
             {types:?} in body {body}"
        );

        // A read changes nothing: the same request answers the same set in the same order.
        let again = describe(case, &router, &launch_template_id, &row.selection).await;
        assert_eq!(
            reported_versions(case, &again),
            reported,
            "case {case:?}: two reads of one template must report the same versions in the \
             same order, got body {again}"
        );
    }
}

/// RULE 1 across a PAGE BOUNDARY: a page carries at most `MaxResults` versions and its token
/// resumes the same descending order, so a walk reports every version once, newest first.
///
/// The rows are the page sizes that cut a five-version template at every position, including
/// one page size past the versions held.
#[tokio::test]
async fn a_page_and_its_token_follow_the_same_descending_order() {
    let (router, _engine) = super::ec2_query::emulator();
    let case = "five versions held, the default on the middle one";
    let launch_template_id =
        template_with_versions(case, &router, "order.paging", 5, 3).await;

    for page_size in 1..=6 {
        let case = format!("{case}, MaxResults={page_size}");
        let mut walked: Vec<ReportedVersion> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut selection = vec![p("MaxResults", &page_size.to_string())];
            if let Some(cursor) = &token {
                selection.push(p("NextToken", cursor));
            }
            let body = describe(&case, &router, &launch_template_id, &selection).await;
            let reported = reported_versions(&case, &body);
            assert!(
                reported.len() <= page_size,
                "case {case:?}: a page carries at most {page_size} versions, got \
                 {reported:?} in body {body}"
            );
            walked.extend(reported);
            token = element(&body, "nextToken");
            pages += 1;
            assert!(
                pages <= 6,
                "case {case:?}: the walk must terminate, got {walked:?} so far"
            );
            if token.is_none() {
                break;
            }
        }
        let expected: Vec<ReportedVersion> =
            (1..=5).rev().map(|number| (number, number == 3)).collect();
        assert_eq!(
            walked, expected,
            "case {case:?}: walking the pages must report every version once, newest first, \
             got {walked:?}"
        );
    }
}

/// One interface row: what it covers, the `NetworkInterface.1.<member>` fields the write
/// sends, the scalar members the read must report back for it, and the security group ids its
/// `groupSet` must carry in that order.
///
/// The member names are the request and response members of
/// `LaunchTemplateInstanceNetworkInterfaceSpecification{Request}`
/// (`smithy_query(query="shape",shape="LaunchTemplateInstanceNetworkInterfaceSpecification")`):
/// `Groups` reaches the wire as `SecurityGroupId.N` and is reported as `groupSet`, and every
/// other member keeps its own name.
struct InterfaceRow {
    case: &'static str,
    request: &'static [(&'static str, &'static str)],
    members: &'static [(&'static str, &'static str)],
    groups: &'static [&'static str],
}

/// A security group id of the right form for a launch parameter: a launch template stores the
/// groups it was given without resolving them, so which group each names is not the subject.
const GROUP_A: &str = "sg-0123456789abcdef0";
/// A second one, so a row can carry more than one group and prove their order survives.
const GROUP_B: &str = "sg-0fedcba987654321f";

/// The interface rows, one per version of the template the test below builds: version `n` is
/// stored with row `n - 1`'s interface.
const INTERFACE_ROWS: [InterfaceRow; 5] = [
    InterfaceRow {
        case: "one security group and nothing about the public IP",
        request: &[("DeviceIndex", "0"), ("SecurityGroupId.1", GROUP_A)],
        members: &[("deviceIndex", "0")],
        groups: &[GROUP_A],
    },
    InterfaceRow {
        case: "the public-IP association and no group",
        request: &[("DeviceIndex", "0"), ("AssociatePublicIpAddress", "true")],
        members: &[("deviceIndex", "0"), ("associatePublicIpAddress", "true")],
        groups: &[],
    },
    InterfaceRow {
        case: "two security groups and the public-IP association turned off",
        request: &[
            ("DeviceIndex", "0"),
            ("SecurityGroupId.1", GROUP_A),
            ("SecurityGroupId.2", GROUP_B),
            ("AssociatePublicIpAddress", "false"),
            ("SubnetId", "subnet-0123456789abcdef0"),
        ],
        members: &[
            ("deviceIndex", "0"),
            ("associatePublicIpAddress", "false"),
            ("subnetId", "subnet-0123456789abcdef0"),
        ],
        groups: &[GROUP_A, GROUP_B],
    },
    InterfaceRow {
        case: "a group beside the public-IP association, a description and a delete flag",
        request: &[
            ("DeviceIndex", "0"),
            ("SecurityGroupId.1", GROUP_B),
            ("AssociatePublicIpAddress", "true"),
            ("Description", "the public interface"),
            ("DeleteOnTermination", "true"),
        ],
        members: &[
            ("deviceIndex", "0"),
            ("associatePublicIpAddress", "true"),
            ("description", "the public interface"),
            ("deleteOnTermination", "true"),
        ],
        groups: &[GROUP_B],
    },
    InterfaceRow {
        case: "an interface on a second network card, with its type and its groups",
        request: &[
            ("DeviceIndex", "1"),
            ("NetworkCardIndex", "1"),
            ("InterfaceType", "interface"),
            ("SecurityGroupId.1", GROUP_B),
            ("SecurityGroupId.2", GROUP_A),
            ("AssociatePublicIpAddress", "true"),
        ],
        members: &[
            ("deviceIndex", "1"),
            ("networkCardIndex", "1"),
            ("interfaceType", "interface"),
            ("associatePublicIpAddress", "true"),
        ],
        groups: &[GROUP_B, GROUP_A],
    },
];

/// The `LaunchTemplateData.NetworkInterface.1.<member>` fields of one row.
fn interface_params(row: &InterfaceRow) -> Vec<(String, String)> {
    row.request
        .iter()
        .map(|(member, value)| data(&format!("NetworkInterface.1.{member}"), value))
        .collect()
}

/// The `(element, text)` pairs of one reported structure's children: the reading both halves
/// of an interface assertion compare against.
type ReportedMembers = Vec<(String, String)>;

/// The one network interface a reported version carries: its scalar members as
/// `(element, text)` pairs, and the `(element, text)` pairs of its `groupSet` entries.
fn reported_interface(
    case: &str,
    version: roxmltree::Node<'_, '_>,
) -> (ReportedMembers, ReportedMembers) {
    let launch_data = child(version, "launchTemplateData")
        .unwrap_or_else(|| panic!("case {case:?}: the reported version carries no launch data"));
    let items = set_items(launch_data, "networkInterfaceSet");
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: expected the one stored network interface, got {} items",
        items.len()
    );
    let interface = items[0];
    let groups = child(interface, "groupSet")
        .map(|set| {
            set.children()
                .filter(roxmltree::Node::is_element)
                .map(|entry| {
                    (
                        entry.tag_name().name().to_string(),
                        entry.text().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let members = interface
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() != "groupSet")
        .map(|node| {
            (
                node.tag_name().name().to_string(),
                node.text().unwrap_or_default().to_string(),
            )
        })
        .collect();
    (members, groups)
}

/// RULES 1 and 3: every version of one template is reported in descending `versionNumber`
/// order, each echoing the network-interface members THAT version was stored with — the
/// security groups it was given and its public-IP association among them.
///
/// Version 1 is stored by `CreateLaunchTemplate` and the rest by
/// `CreateLaunchTemplateVersion`, so both writers' stored data is read back through the same
/// projection; the rows differ along which interface members the version carries.
#[tokio::test]
async fn each_reported_version_echoes_the_network_interface_it_was_stored_with() {
    let (router, _engine) = super::ec2_query::emulator();

    let mut params = vec![
        p("LaunchTemplateName", "interfaces.per.version"),
        data("ImageId", SOME_AMI),
    ];
    params.extend(interface_params(&INTERFACE_ROWS[0]));
    let body = ok(
        INTERFACE_ROWS[0].case,
        &router,
        "CreateLaunchTemplate",
        &params,
    )
    .await;
    let launch_template_id = element(&body, "launchTemplateId").unwrap_or_else(|| {
        panic!("the create must report the id it minted: {body}")
    });

    for row in &INTERFACE_ROWS[1..] {
        let mut params = vec![p("LaunchTemplateId", &launch_template_id)];
        params.extend(interface_params(row));
        ok(row.case, &router, "CreateLaunchTemplateVersion", &params).await;
    }

    let case = "every version of one template, read back at once";
    let body = describe(case, &router, &launch_template_id, &[]).await;
    let parsed = document(case, &body);
    let items: Vec<roxmltree::Node<'_, '_>> = parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "versionNumber").is_some())
        .collect();
    assert_eq!(
        items.len(),
        INTERFACE_ROWS.len(),
        "case {case:?}: expected one item per stored version, got {} in body {body}",
        items.len()
    );

    for (index, row) in INTERFACE_ROWS.iter().enumerate() {
        let case = row.case;
        let number = i64::try_from(index).unwrap_or_default() + 1;
        // RULE 1: the newest version is reported first, so version `index + 1` sits at the
        // position that many places from the END of the set — and the interface asserted
        // below is the one THAT version was created with.
        let item = items[INTERFACE_ROWS.len() - 1 - index];
        let reported_number = child_text(item, "versionNumber")
            .and_then(|number| number.parse::<i64>().ok());
        assert_eq!(
            reported_number,
            Some(number),
            "case {case:?}: expected version {number} at position {} of the version set, \
             got {reported_number:?} in body {body}",
            INTERFACE_ROWS.len() - 1 - index
        );

        let (members, groups) = reported_interface(case, item);
        let expected_members: ReportedMembers = row
            .members
            .iter()
            .map(|(member, value)| ((*member).to_string(), (*value).to_string()))
            .collect();
        let mut sorted = members.clone();
        sorted.sort();
        let mut expected_sorted = expected_members.clone();
        expected_sorted.sort();
        assert_eq!(
            sorted, expected_sorted,
            "case {case:?}: expected version {number}'s interface to report the members \
             {expected_sorted:?}, got {sorted:?} in body {body}"
        );

        // "The IDs of one or more security groups"
        // (`LaunchTemplateInstanceNetworkInterfaceSpecification$Groups`), reported as the
        // `groupSet` of the interface, each entry under the member's own name.
        let expected_groups: ReportedMembers = row
            .groups
            .iter()
            .map(|group| ("groupId".to_string(), (*group).to_string()))
            .collect();
        assert_eq!(
            groups, expected_groups,
            "case {case:?}: expected version {number}'s interface to report the groupSet \
             {expected_groups:?}, got {groups:?} in body {body}"
        );
    }
}
