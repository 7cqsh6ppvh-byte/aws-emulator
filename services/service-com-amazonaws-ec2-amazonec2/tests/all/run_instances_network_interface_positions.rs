// SPDX-License-Identifier: CC0-1.0

//! Where a launch attaches each network interface it names, and what it is refused for,
//! driven over the wire the service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML).
//!
//! THE RULES under test:
//!
//! 1. A DEVICE INDEX IS A POSITION ON A NETWORK CARD. "Some instance types support multiple
//!    network cards" (`InstanceNetworkInterfaceSpecification$NetworkCardIndex`) and a device
//!    index is "the position of the network interface in the attachment order" (`$DeviceIndex`)
//!    on the card it attaches to — so two interfaces conflict only when they ask for the same
//!    device index ON THE SAME CARD, and the same index on two different cards is no conflict
//!    at all.
//! 2. A POSITION IS THE REQUEST'S TO NAME. "If you specify a network interface when launching
//!    an instance, you must specify the device index" (`$DeviceIndex`), so an entry the REQUEST
//!    sent without one is refused and two of its entries at one position of one card are
//!    refused for that; a set merged in from a LAUNCH TEMPLATE is a launch parameter the caller
//!    did not spell out, so the service attaches it in the order the template lists it — each
//!    entry at the position it names when that position is free on its card, and at the next
//!    free position on that card otherwise — and such a launch is served rather than refused.
//! 3. THE REQUEST IS VALIDATED BEFORE THE DRY-RUN VERDICT. `DryRun` "checks whether you have
//!    the required permissions for the action, without actually making the request … If you
//!    have the required permissions, the error response is DryRunOperation"
//!    (`RunInstancesRequest$DryRun`), so a request that is itself malformed is answered with
//!    its OWN refusal whether or not the flag is set, and only a request that would have gone
//!    on is answered the verdict — which is why every row below asserts the same outcome with
//!    the flag and without it.
//!
//! Each table row is a distinct input along what the rules generalise over — how many
//! interfaces the launch names, which positions and cards they ask for, which side (request or
//! template) named them, and whether the dry-run flag is set — so no row is the specification.
//! Nothing here waits on a clock.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, emulator, error_code, error_message};
use super::wire::{child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The AMI every launch here runs from.
const IMAGE_ID: &str = "ami-00000000000000011";

/// The status EC2 answers a refused request with.
const REFUSED: u16 = 400;

/// The status a dry run that would have succeeded answers with: "Request would have
/// succeeded, but DryRun flag is set." is a `PRECONDITION FAILED` on the wire.
const DRY_RUN_STATUS: u16 = 412;

/// What EC2 answers a dry run that would have gone on.
const DRY_RUN_CODE: &str = "DryRunOperation";

/// The sentence EC2 answers an entry that names no position with — fixed text.
const WITHOUT_A_DEVICE_INDEX: &str = "Each network interface requires a device index.";

/// The sentence EC2 answers a set with no interface at the primary position with.
const WITHOUT_A_PRIMARY: &str = "When specifying network interfaces, you must include a device \
                                 at index 0.";

/// The sentence EC2 answers a launch asking for a public address beside several interfaces.
const PUBLIC_IP_WITH_SEVERAL: &str = "The associatePublicIPAddress parameter cannot be \
                                      specified when launching with multiple network \
                                      interfaces.";

/// The placement group the launched instance reports, read inside its `<placement>` element so
/// a SECURITY group's `groupName` elsewhere in the body is never read as this one.
fn placement_group_name(case: &str, body: &str) -> Option<String> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "placement")
        .and_then(|placement| child_text(placement, "groupName"))
}

/// One `NetworkInterface.<n>.<member>` field of a launch.
fn interface(position: usize, member: &str, value: &str) -> (String, String) {
    param(&format!("NetworkInterface.{position}.{member}"), value)
}

/// One `LaunchTemplateData.NetworkInterface.<n>.<member>` field of a template.
fn template_interface(position: usize, member: &str, value: &str) -> (String, String) {
    param(
        &format!("LaunchTemplateData.NetworkInterface.{position}.{member}"),
        value,
    )
}

/// The launch's own members beside the interfaces it names.
fn launch(dry_run: bool) -> Vec<(String, String)> {
    let mut params = vec![
        param("ImageId", IMAGE_ID),
        param("MinCount", "1"),
        param("MaxCount", "1"),
    ];
    if dry_run {
        params.push(param("DryRun", "true"));
    }
    params
}

/// Create a launch template whose first version carries `data`, and answer its id.
async fn create_template(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    data: &[(String, String)],
) -> String {
    let mut params = vec![
        param("LaunchTemplateName", name),
        param("LaunchTemplateData.ImageId", IMAGE_ID),
    ];
    params.extend_from_slice(data);
    let (status, body) = call(router, REGION, "CreateLaunchTemplate", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateLaunchTemplate, got {status} with body \
         {body}"
    );
    element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report its id: {body}"))
}

/// How many instances the account holds, so a refusal can be shown to have minted none.
async fn instance_count(router: &MultiServiceRouter) -> usize {
    let (status, body) = call(router, REGION, "DescribeInstances", &[]).await;
    assert_eq!(status, 200, "DescribeInstances must be served, got {body}");
    body.matches("<instanceId>").count()
}

/// One refusal row: the case, the interface fields, the code and the message.
type RefusalRow = (&'static str, Vec<(String, String)>, &'static str, &'static str);

/// One row of the network-card table: the case, the interface fields, and whether the launch
/// is one the service goes on with.
type CardRow = (&'static str, Vec<(String, String)>, bool);

/// One row of the placement table: the case, the placement fields, and the member its refusal
/// has to name.
type PlacementRow = (&'static str, Vec<(String, String)>, &'static str);

/// RULE 2 and RULE 3: an interface the REQUEST names without a position is refused — with the
/// dry-run flag set and without it — and the refused launch mints nothing.
#[tokio::test]
async fn an_interface_the_request_names_without_a_position_is_refused() {
    // The rows differ in how many interfaces the launch names, which of them carries a
    // position, and which other members the entry carries beside it.
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "one interface carrying only a subnet",
            vec![interface(1, "SubnetId", "subnet-0123456789abcdef0")],
        ),
        (
            "one interface carrying only the public-address flag",
            vec![interface(1, "AssociatePublicIpAddress", "true")],
        ),
        (
            "one interface carrying only its groups",
            vec![interface(1, "SecurityGroupId.1", "sg-0123456789abcdef0")],
        ),
        (
            "two interfaces, the second without a position",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(2, "SubnetId", "subnet-0123456789abcdef0"),
            ],
        ),
        (
            "two interfaces, the first without a position",
            vec![
                interface(1, "SubnetId", "subnet-0123456789abcdef0"),
                interface(2, "DeviceIndex", "1"),
            ],
        ),
        (
            "two interfaces, neither with a position",
            vec![
                interface(1, "Description", "a"),
                interface(2, "Description", "b"),
            ],
        ),
    ];

    for (case, fields) in rows {
        for dry_run in [false, true] {
            let case = format!("{case} (DryRun={dry_run})");
            let (router, _engine) = emulator();
            let mut params = launch(dry_run);
            params.extend(fields.clone());
            let (status, body) = call(&router, REGION, "RunInstances", &params).await;
            assert_eq!(
                status, REFUSED,
                "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "InvalidParameterValue",
                "case {case:?}: expected InvalidParameterValue, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message, WITHOUT_A_DEVICE_INDEX,
                "case {case:?}: expected {WITHOUT_A_DEVICE_INDEX:?}, got {message:?}"
            );
            let held = instance_count(&router).await;
            assert_eq!(
                held, 0,
                "case {case:?}: a refused launch mints nothing, got {held} instance(s)"
            );
        }
    }
}

/// RULE 1 and RULE 3: two interfaces the REQUEST names at one position ON ONE CARD are refused
/// — with the dry-run flag set and without it — and the same position on two different cards
/// is served.
#[tokio::test]
async fn one_position_per_network_card_is_the_whole_conflict() {
    // (case, the interface fields, whether the launch is admissible)
    let rows: Vec<CardRow> = vec![
        (
            "two interfaces at position 0 of card 0",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(2, "DeviceIndex", "0"),
            ],
            false,
        ),
        (
            "two interfaces at position 1 of card 0",
            vec![
                interface(1, "DeviceIndex", "1"),
                interface(2, "DeviceIndex", "1"),
            ],
            false,
        ),
        (
            "two interfaces at position 0, each on a card of its own",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(1, "NetworkCardIndex", "0"),
                interface(2, "DeviceIndex", "0"),
                interface(2, "NetworkCardIndex", "1"),
            ],
            true,
        ),
        (
            "two interfaces at position 0, one on each of two cards",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(1, "NetworkCardIndex", "0"),
                interface(2, "DeviceIndex", "0"),
                interface(2, "NetworkCardIndex", "2"),
            ],
            true,
        ),
        (
            "the primary interface beside one at position 1 of another card",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(2, "DeviceIndex", "1"),
                interface(2, "NetworkCardIndex", "1"),
            ],
            true,
        ),
        (
            "two interfaces on one card at positions of their own",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(2, "DeviceIndex", "1"),
            ],
            true,
        ),
    ];

    for (case, fields, admissible) in rows {
        for dry_run in [true, false] {
            let case = format!("{case} (DryRun={dry_run})");
            let (router, _engine) = emulator();
            let mut params = launch(dry_run);
            params.extend(fields.clone());
            let (status, body) = call(&router, REGION, "RunInstances", &params).await;
            if admissible {
                // The flag decides only whether the launch is CARRIED OUT: a set the service
                // can attach is answered the verdict under the flag and the instance without
                // it.
                let expected = if dry_run { DRY_RUN_STATUS } else { 200 };
                assert_eq!(
                    status, expected,
                    "case {case:?}: expected HTTP {expected}, got {status} with body {body}"
                );
                if dry_run {
                    let code = error_code(&body);
                    assert_eq!(
                        code, DRY_RUN_CODE,
                        "case {case:?}: expected {DRY_RUN_CODE}, got {code:?} in {body}"
                    );
                }
                continue;
            }
            assert_eq!(
                status, REFUSED,
                "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "InvalidParameterValue",
                "case {case:?}: expected InvalidParameterValue, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert!(
                message.contains("for parameter deviceIndex is invalid")
                    && message.contains("device index of its own"),
                "case {case:?}: expected the conflicting-position sentence, got {message:?}"
            );
            let held = instance_count(&router).await;
            assert_eq!(
                held, 0,
                "case {case:?}: a refused launch mints nothing, got {held} instance(s)"
            );
        }
    }
}

/// RULE 2: a set of interfaces merged in from a LAUNCH TEMPLATE is attached in the order the
/// template lists it — each entry at the position it names when that position is free on its
/// card and at the next free one otherwise — so such a launch is served, both as a probe and
/// for real, and every interface ends up at a position of its own.
///
/// The rows differ in how many entries the template carries, which of them name a position,
/// whether two of them name the SAME position, and how many cards they are spread over.
#[tokio::test]
async fn a_template_interface_without_a_position_is_given_one() {
    // (case, the template's interface fields, the positions per card the instance must end up
    //  with, as `(networkCardIndex, deviceIndex)` pairs)
    type TemplateRow = (&'static str, Vec<(String, String)>, Vec<(i32, i32)>);
    let rows: Vec<TemplateRow> = vec![
        (
            "one interface with no position",
            vec![template_interface(1, "Description", "primary")],
            vec![(0, 0)],
        ),
        (
            "two interfaces with no position",
            vec![
                template_interface(1, "Description", "primary"),
                template_interface(2, "Description", "secondary"),
            ],
            vec![(0, 0), (0, 1)],
        ),
        (
            "one interface at a position of its own and one with none",
            vec![
                template_interface(1, "DeviceIndex", "0"),
                template_interface(2, "Description", "secondary"),
            ],
            vec![(0, 0), (0, 1)],
        ),
        (
            "two interfaces, each at a position of its own",
            vec![
                template_interface(1, "DeviceIndex", "0"),
                template_interface(2, "DeviceIndex", "1"),
            ],
            vec![(0, 0), (0, 1)],
        ),
        (
            "two interfaces naming ONE position, which the service spreads",
            vec![
                template_interface(1, "DeviceIndex", "0"),
                template_interface(2, "DeviceIndex", "0"),
            ],
            vec![(0, 0), (0, 1)],
        ),
        (
            "interfaces on two cards, neither naming a position",
            vec![
                template_interface(1, "NetworkCardIndex", "0"),
                template_interface(2, "NetworkCardIndex", "1"),
            ],
            vec![(0, 0), (1, 0)],
        ),
        (
            "interfaces on two cards naming one position each",
            vec![
                template_interface(1, "DeviceIndex", "0"),
                template_interface(1, "NetworkCardIndex", "0"),
                template_interface(2, "DeviceIndex", "0"),
                template_interface(2, "NetworkCardIndex", "1"),
            ],
            vec![(0, 0), (1, 0)],
        ),
    ];

    for (index, (case, data, expected_positions)) in rows.into_iter().enumerate() {
        let (router, _engine) = emulator();
        let name = format!("template-{index}");
        let launch_template_id = create_template(&router, case, &name, &data).await;
        let mut params = launch(true);
        params.push(param("LaunchTemplate.LaunchTemplateId", &launch_template_id));
        let (status, body) = call(&router, REGION, "RunInstances", &params).await;
        assert_eq!(
            status, DRY_RUN_STATUS,
            "case {case:?}: expected HTTP {DRY_RUN_STATUS}, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, DRY_RUN_CODE,
            "case {case:?}: expected {DRY_RUN_CODE}, got {code:?} in {body}"
        );

        // And the same template drives a REAL launch: the instance it mints holds one
        // interface per entry of the template, each at a position of its own on its card.
        let mut params = launch(false);
        params.push(param("LaunchTemplate.LaunchTemplateId", &launch_template_id));
        let (status, body) = call(&router, REGION, "RunInstances", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 without the flag, got {status} with body {body}"
        );
        let mut reported: Vec<(i32, i32)> = elements(&body, "networkCardIndex")
            .iter()
            .zip(elements(&body, "deviceIndex").iter())
            .filter_map(|(card, index)| Some((card.parse().ok()?, index.parse().ok()?)))
            .collect();
        reported.sort_unstable();
        let mut expected = expected_positions.clone();
        expected.sort_unstable();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the instance's interfaces at {expected:?} as \
             (networkCardIndex, deviceIndex), got {reported:?} in {body}"
        );
    }
}

/// RULE 2 at the edge of the member's range: a template entry naming a position at the very
/// top of `DeviceIndex`'s 32-bit range is answered a refusal — never a position past the range,
/// and never a fault — whether it is the only entry or one of two naming it on one card.
///
/// The rows differ in how many entries name that position, which is what the service's search
/// for a free one has to stay bounded over.
#[tokio::test]
async fn a_template_position_at_the_top_of_the_range_is_refused_not_stepped_past() {
    let top = i32::MAX.to_string();
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "one entry at the top of the range",
            vec![template_interface(1, "DeviceIndex", &top)],
        ),
        (
            "two entries of one card at the top of the range",
            vec![
                template_interface(1, "DeviceIndex", &top),
                template_interface(2, "DeviceIndex", &top),
            ],
        ),
    ];

    for (index, (case, data)) in rows.into_iter().enumerate() {
        let (router, _engine) = emulator();
        let name = format!("top-of-range-{index}");
        let launch_template_id = create_template(&router, case, &name, &data).await;
        for dry_run in [true, false] {
            let case = format!("{case} (DryRun={dry_run})");
            let mut params = launch(dry_run);
            params.push(param("LaunchTemplate.LaunchTemplateId", &launch_template_id));
            let (status, body) = call(&router, REGION, "RunInstances", &params).await;
            assert_eq!(
                status, REFUSED,
                "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
            );
            let held = instance_count(&router).await;
            assert_eq!(
                held, 0,
                "case {case:?}: a refused launch mints nothing, got {held} instance(s)"
            );
        }
    }
}

/// RULE 1 and RULE 3, the refusals a set of interfaces earns before the verdict: a set with no
/// interface at the primary position, and a public address asked for beside several
/// interfaces.
#[tokio::test]
async fn a_set_of_interfaces_no_instance_could_hold_is_refused_before_the_verdict() {
    let rows: Vec<RefusalRow> = vec![
        (
            "one interface at position 1",
            vec![interface(1, "DeviceIndex", "1")],
            "UnsupportedOperation",
            WITHOUT_A_PRIMARY,
        ),
        (
            "two interfaces, at positions 1 and 2",
            vec![
                interface(1, "DeviceIndex", "1"),
                interface(2, "DeviceIndex", "2"),
            ],
            "UnsupportedOperation",
            WITHOUT_A_PRIMARY,
        ),
        (
            "a public address beside two interfaces",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(2, "DeviceIndex", "1"),
                interface(2, "AssociatePublicIpAddress", "true"),
            ],
            "InvalidParameterCombination",
            PUBLIC_IP_WITH_SEVERAL,
        ),
        (
            "a public address beside two interfaces at one position, which it is told first",
            vec![
                interface(1, "DeviceIndex", "0"),
                interface(1, "AssociatePublicIpAddress", "true"),
                interface(2, "DeviceIndex", "0"),
            ],
            "InvalidParameterCombination",
            PUBLIC_IP_WITH_SEVERAL,
        ),
    ];

    for (case, fields, expected_code, expected_message) in rows {
        for dry_run in [false, true] {
            let case = format!("{case} (DryRun={dry_run})");
            let (router, _engine) = emulator();
            let mut params = launch(dry_run);
            params.extend(fields.clone());
            let (status, body) = call(&router, REGION, "RunInstances", &params).await;
            assert_eq!(
                status, REFUSED,
                "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, expected_code,
                "case {case:?}: expected {expected_code}, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message, expected_message,
                "case {case:?}: expected {expected_message:?}, got {message:?}"
            );
        }
    }
}

/// RULE 3 for the PLACEMENT the launch names: the two spellings of one zone, and of one
/// placement group, cannot be given together, and a zone id names the zone the instance is
/// placed in — all of it before the dry-run verdict.
#[tokio::test]
async fn a_placement_that_names_one_fact_twice_is_refused_before_the_verdict() {
    let rows: Vec<PlacementRow> = vec![
        (
            "a zone and a zone id",
            vec![
                param("Placement.AvailabilityZone", "us-west-2a"),
                param("Placement.AvailabilityZoneId", "usw2-az1"),
            ],
            "availabilityZone",
        ),
        (
            "a placement group named twice",
            vec![
                param("Placement.GroupName", "web"),
                param("Placement.GroupId", "pg-0123456789abcdef0"),
            ],
            "groupId",
        ),
        (
            "a host resource group beside a tenancy that is not host",
            vec![
                param(
                    "Placement.HostResourceGroupArn",
                    "arn:aws:resource-groups:us-west-2:000000000000:group/hosts",
                ),
                param("Placement.Tenancy", "dedicated"),
            ],
            "hostResourceGroupArn",
        ),
    ];

    for (case, fields, named) in rows {
        for dry_run in [false, true] {
            let case = format!("{case} (DryRun={dry_run})");
            let (router, _engine) = emulator();
            let mut params = launch(dry_run);
            params.extend(fields.clone());
            let (status, body) = call(&router, REGION, "RunInstances", &params).await;
            assert_eq!(
                status, REFUSED,
                "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "InvalidParameterCombination",
                "case {case:?}: expected InvalidParameterCombination, got {code:?} in {body}"
            );
            let message = error_message(&body);
            assert!(
                message.contains(named),
                "case {case:?}: expected the sentence to name {named:?}, got {message:?}"
            );
        }
    }

    // A zone id ALONE is the other spelling of the zone, so the instance is placed in the
    // zone that id names rather than in the Region's first — and an id the Region has no zone
    // for refuses the launch.
    let (router, _engine) = emulator();
    let (status, zones) = call(&router, REGION, "DescribeAvailabilityZones", &[]).await;
    assert_eq!(
        status, 200,
        "DescribeAvailabilityZones must be served: {zones}"
    );
    let zone_names = elements(&zones, "zoneName");
    let zone_ids = elements(&zones, "zoneId");
    assert!(
        zone_names.len() > 1 && zone_names.len() == zone_ids.len(),
        "the Region must publish several zones, each with an id, for this row: {zones}"
    );
    // The LAST zone of the Region, so the row cannot pass by the Region's default choice.
    let zone_name = zone_names.last().expect("a zone name").clone();
    let zone_id = zone_ids.last().expect("a zone id").clone();
    let mut params = launch(false);
    params.push(param("Placement.AvailabilityZoneId", &zone_id));
    let (status, body) = call(&router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case \"a zone id alone\": expected HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "availabilityZone").as_deref(),
        Some(zone_name.as_str()),
        "case \"a zone id alone\": expected the instance in {zone_name}, got {body}"
    );

    let mut params = launch(false);
    params.push(param("Placement.AvailabilityZoneId", "usw2-az99"));
    let (status, body) = call(&router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, REFUSED,
        "case \"a zone id the Region has no zone for\": expected HTTP {REFUSED}, got {status} \
         with body {body}"
    );
    let message = error_message(&body);
    assert!(
        message.contains("usw2-az99"),
        "case \"a zone id the Region has no zone for\": expected the sentence to name the id, \
         got {message:?}"
    );
}

/// RULE 3 for the placement group a launch JOINS: a group named by id is resolved against the
/// account's groups exactly as one named by name is — the instance reports the group it joined,
/// and an id the account holds no group for refuses the launch with the group's own code,
/// before the verdict.
///
/// The rows differ along which key names the group (its name, its id) and along the id's form
/// for the refusals.
#[tokio::test]
async fn a_placement_group_named_by_id_is_resolved_against_the_account() {
    let (router, _engine) = emulator();
    let (status, created) = call(
        &router,
        REGION,
        "CreatePlacementGroup",
        &[
            param("GroupName", "web.tier"),
            param("Strategy", "cluster"),
        ],
    )
    .await;
    assert_eq!(status, 200, "the group must be created, got {created}");
    let group_id = element(&created, "groupId")
        .unwrap_or_else(|| panic!("the create must report the group's id: {created}"));

    // Either key places the instance in THAT group, which the launch reports back.
    for (case, key, value) in [
        ("the group's name", "Placement.GroupName", "web.tier"),
        ("the group's id", "Placement.GroupId", group_id.as_str()),
    ] {
        let mut params = launch(false);
        params.push(param(key, value));
        let (status, body) = call(&router, REGION, "RunInstances", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            placement_group_name(case, &body).as_deref(),
            Some("web.tier"),
            "case {case:?}: expected the instance to report the group it joined, got {body}"
        );
    }

    // And an id the account holds no group for refuses the launch, with the flag and without
    // it, under the placement group's own code.
    for group_id in ["pg-0123456789abcdef0", "pg-00000000000000001"] {
        for dry_run in [true, false] {
            let case = format!("the id {group_id} (DryRun={dry_run})");
            let mut params = launch(dry_run);
            params.push(param("Placement.GroupId", group_id));
            let (status, body) = call(&router, REGION, "RunInstances", &params).await;
            assert_eq!(
                status, REFUSED,
                "case {case:?}: expected HTTP {REFUSED}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, "InvalidPlacementGroup.Unknown",
                "case {case:?}: expected the group's own not-found code, got {code:?} in \
                 {body}"
            );
            let message = error_message(&body);
            assert!(
                message.contains(group_id),
                "case {case:?}: expected the sentence to name the id, got {message:?}"
            );
        }
    }
}
