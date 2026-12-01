// SPDX-License-Identifier: CC0-1.0

//! Every network interface a group's launch-template version declares has to state the device
//! index it is attached at — driven end to end over the wire this service speaks (`awsQuery`),
//! with Amazon EC2 on the same engine so the templates under test are the account's own.
//!
//! RULE: "the device index for the network interface attachment … Each network interface is of
//! type `interface`, you must specify a device index"
//! (`LaunchTemplateInstanceNetworkInterfaceSpecificationRequest$DeviceIndex`) — the index is the
//! POSITION an interface is attached at, so a request that points an Auto Scaling group at a
//! launch-template version declaring an interface without one is refused with HTTP 400, the
//! error code `InvalidQueryParameter` in a `Sender` envelope and the sentence
//! [`REQUIRES_A_DEVICE_INDEX`], and the group is left exactly as it was. A version that declares
//! no interface at all states nothing to refuse: the launch is given the single primary
//! interface the launching service creates for it.
//!
//! The rows span what the rule generalises over: HOW MANY interfaces the version declares, WHICH
//! of them states no index (the only one, the first of two, the second of two), WHICH
//! interface-level options the indexless entry carries beside nothing at all, and — on the served
//! side — WHICH indexes the entries state (the primary one, one above it, one per entry).
//!
//! The same rule is driven through every request that CONFIGURES a group from a launch template:
//! `CreateAutoScalingGroup`, `UpdateAutoScalingGroup` (where the group's stored reference is read
//! back to show the refusal moved nothing) and the desired configuration of
//! `StartInstanceRefresh`. One table also spans the VERSION selector, because the rule is about
//! the version a reference resolves to rather than about the template: the same template holds a
//! version with an index and one without.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2::state as ec2;

use crate::support::{
    borrowed, ec2_query, emulator, group_exists, p, query, reported_launch_template_id, tag_value,
    xml_unescape, SEEDED_IMAGE_ID, SEEDED_INSTANCE_TYPE, REGION,
};

/// The sentence Amazon EC2 Auto Scaling refuses such a request with, spelled out here rather
/// than imported so a wrong constant in the implementation cannot make this suite pass.
const REQUIRES_A_DEVICE_INDEX: &str =
    "Incompatible launch template: Each network interface requires a device index.";

/// The error code it carries: the code this service answers a request whose members are each
/// well-formed but whose referenced launch source cannot serve the group being configured.
const REFUSAL_CODE: &str = "InvalidQueryParameter";

/// The fault the query envelope reports it as — a bad request is the CALLER's fault.
const REFUSAL_TYPE: &str = "Sender";

/// One row: the case, the network interfaces the launch-template version declares (each entry a
/// list of its own members), and whether a request pointing a group at that version is served.
struct Row {
    case: &'static str,
    interfaces: &'static [&'static [(&'static str, &'static str)]],
    served: bool,
}

/// The table every operation below is driven over.
///
/// The members the indexless entries carry are interface-level options that name no resource of
/// the account (`AssociatePublicIpAddress`, `Description`, `DeleteOnTermination`, `InterfaceType`,
/// `Ipv6AddressCount` on
/// `LaunchTemplateInstanceNetworkInterfaceSpecificationRequest`), so each row turns on the
/// device index alone.
const ROWS: &[Row] = &[
    Row {
        case: "the only interface states a public-address flag and no index",
        interfaces: &[&[("AssociatePublicIpAddress", "true")]],
        served: false,
    },
    Row {
        case: "the only interface states nothing but a description",
        interfaces: &[&[("Description", "the group's interface")]],
        served: false,
    },
    Row {
        case: "the only interface states several options and no index",
        interfaces: &[&[
            ("DeleteOnTermination", "true"),
            ("InterfaceType", "interface"),
            ("Ipv6AddressCount", "1"),
        ]],
        served: false,
    },
    Row {
        case: "two interfaces, the second of them stating no index",
        interfaces: &[&[("DeviceIndex", "0")], &[("DeleteOnTermination", "true")]],
        served: false,
    },
    Row {
        case: "two interfaces, the first of them stating no index",
        interfaces: &[
            &[("AssociatePublicIpAddress", "false")],
            &[("DeviceIndex", "1")],
        ],
        served: false,
    },
    Row {
        case: "three interfaces, the last of them stating no index",
        interfaces: &[
            &[("DeviceIndex", "0")],
            &[("DeviceIndex", "1")],
            &[("Description", "a third interface")],
        ],
        served: false,
    },
    Row {
        case: "a version declaring no network interface at all",
        interfaces: &[],
        served: true,
    },
    Row {
        // The recorded shape with its index stated: the rule turns on the device index, not on
        // the options the entry carries beside it.
        case: "the only interface sits at the primary index and asks for a public address",
        interfaces: &[&[("DeviceIndex", "0"), ("AssociatePublicIpAddress", "true")]],
        served: true,
    },
    Row {
        case: "the only interface sits at an index above the primary one",
        interfaces: &[&[("DeviceIndex", "1"), ("Description", "a secondary")]],
        served: true,
    },
    Row {
        case: "two interfaces, each at an index of its own",
        interfaces: &[
            &[("DeviceIndex", "0"), ("Description", "the primary")],
            &[("DeviceIndex", "1")],
        ],
        served: true,
    },
];

/// The `<Message>` of an answered refusal, decoded the way a client reads it.
fn message(body: &str) -> String {
    xml_unescape(&tag_value(body, "Message"))
}

/// The launch parameters one version carries: an image and an instance type so the version is
/// one an instance could be launched from at all, plus the interfaces a row declares.
fn template_data(interfaces: &[&[(&str, &str)]]) -> Vec<(String, String)> {
    let mut params = vec![
        p("LaunchTemplateData.ImageId", SEEDED_IMAGE_ID),
        p("LaunchTemplateData.InstanceType", SEEDED_INSTANCE_TYPE),
    ];
    for (position, interface) in interfaces.iter().enumerate() {
        for (member, value) in interface.iter() {
            params.push(p(
                &format!(
                    "LaunchTemplateData.NetworkInterface.{}.{member}",
                    position + 1
                ),
                *value,
            ));
        }
    }
    params
}

/// Create one launch template over Amazon EC2's own wire, whose first version declares
/// `interfaces`, and answer the id that service minted.
async fn create_template(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    interfaces: &[&[(&str, &str)]],
) -> String {
    let mut params = vec![p("LaunchTemplateName", name)];
    params.extend(template_data(interfaces));
    let (status, body) = ec2_query(router, "CreateLaunchTemplate", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate must answer 200 — a launch template is a set of \
         launch PARAMETERS, got {status}: {body}"
    );
    let id = tag_value(&body, "launchTemplateId");
    assert!(
        !id.is_empty(),
        "case {case:?}: CreateLaunchTemplate must report the template's id, got {body}"
    );
    id
}

/// Add one version to an existing template and answer the version number Amazon EC2 minted.
async fn create_version(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    interfaces: &[&[(&str, &str)]],
) -> String {
    let mut params = vec![p("LaunchTemplateName", name)];
    params.extend(template_data(interfaces));
    let (status, body) = ec2_query(router, "CreateLaunchTemplateVersion", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion must answer 200, got {status}: {body}"
    );
    let version = tag_value(&body, "versionNumber");
    assert!(
        !version.is_empty(),
        "case {case:?}: the new version must report its number, got {body}"
    );
    version
}

/// The name of the Region's first Availability Zone, from Amazon EC2's own catalog.
fn first_zone() -> String {
    ec2::availability_zones_in_region(REGION)
        .first()
        .expect("the Region must have Availability Zones for a group to be placed in")
        .zone_name
        .clone()
}

/// The parameters of a create that is valid apart from its launch source: a group of the
/// Region's first zone that holds no capacity.
fn base_create(name: &str) -> Vec<(String, String)> {
    vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "1"),
        p("AvailabilityZones.member.1", first_zone()),
    ]
}

/// Assert one answered refusal is the one the rule states: the status, the fault, the code and
/// the sentence.
fn assert_refused(case: &str, status: u16, body: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected the request to be refused, got {status}: {body}"
    );
    assert_eq!(
        tag_value(body, "Type"),
        REFUSAL_TYPE,
        "case {case:?}: expected a {REFUSAL_TYPE} fault, got {body}"
    );
    assert_eq!(
        tag_value(body, "Code"),
        REFUSAL_CODE,
        "case {case:?}: expected the error code {REFUSAL_CODE}, got {body}"
    );
    assert_eq!(
        message(body),
        REQUIRES_A_DEVICE_INDEX,
        "case {case:?}: expected AWS's sentence for an interface stating no device index, got \
         {body}"
    );
}

/// RULE: a create pointed at a version declaring an interface without a device index is refused
/// and stores no group, while one whose every declared interface states its index is served.
#[tokio::test]
async fn a_create_requires_a_device_index_on_every_declared_interface() {
    for (index, row) in ROWS.iter().enumerate() {
        let (router, _engine) = emulator();
        let template = format!("lt-device-index-create-{index}");
        let template_id = create_template(&router, row.case, &template, row.interfaces).await;

        let group = format!("asg-device-index-create-{index}");
        let mut params = base_create(&group);
        params.push(p("LaunchTemplate.LaunchTemplateName", template.clone()));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {:?}: expected the create to be served, got {status}: {body}",
                row.case
            );
            assert_eq!(
                reported_launch_template_id(&router, &group).await,
                template_id,
                "case {:?}: the created group must launch from the template it named",
                row.case
            );
            continue;
        }
        assert_refused(row.case, status, &body);
        assert!(
            !group_exists(&router, &group).await,
            "case {:?}: the refused create must leave no group behind",
            row.case
        );
    }
}

/// RULE: the same holds for an update, which carries the same launch-template reference — a
/// refused update leaves the group launching from exactly what it launched from before.
#[tokio::test]
async fn an_update_requires_a_device_index_on_every_declared_interface() {
    let (router, _engine) = emulator();
    // The template every group here starts on: one version declaring one interface at the
    // primary index, so the group's own reference satisfies the rule before the update.
    let held = "lt-device-index-held";
    let held_id = create_template(&router, "the held template", held, &[&[("DeviceIndex", "0")]])
        .await;

    for (index, row) in ROWS.iter().enumerate() {
        let template = format!("lt-device-index-update-{index}");
        let template_id = create_template(&router, row.case, &template, row.interfaces).await;

        let group = format!("asg-device-index-update-{index}");
        let mut params = base_create(&group);
        params.push(p("LaunchTemplate.LaunchTemplateName", held));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {:?}: the group must be created on the held template, got {status}: {body}",
            row.case
        );

        let (status, body) = query(
            &router,
            "UpdateAutoScalingGroup",
            &borrowed(&[
                p("AutoScalingGroupName", group.clone()),
                p("LaunchTemplate.LaunchTemplateName", template.clone()),
            ]),
        )
        .await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {:?}: expected the update to be served, got {status}: {body}",
                row.case
            );
            assert_eq!(
                reported_launch_template_id(&router, &group).await,
                template_id,
                "case {:?}: the served update must move the group onto the named template",
                row.case
            );
            continue;
        }
        assert_refused(row.case, status, &body);
        assert_eq!(
            reported_launch_template_id(&router, &group).await,
            held_id,
            "case {:?}: the refused update must leave the group's launch template as it was",
            row.case
        );
    }
}

/// RULE: the rule is read off the VERSION the reference resolves to, so one template can hold a
/// version a group may be pointed at and one it may not — whichever way the reference names it.
#[tokio::test]
async fn the_version_the_reference_resolves_to_is_the_one_held_to_the_rule() {
    let (router, _engine) = emulator();
    let template = "lt-device-index-versions";
    let case = "a template holding both kinds of version";
    let template_id =
        create_template(&router, case, template, &[&[("DeviceIndex", "0")]]).await;
    // A second version whose interface states the public-address flag and no index: the
    // template's newest version is one no group may be pointed at.
    let second = create_version(
        &router,
        case,
        template,
        &[&[("AssociatePublicIpAddress", "true")]],
    )
    .await;
    assert_eq!(
        second, "2",
        "the second version must be minted next, got {second}"
    );

    let group = "asg-device-index-versions";
    let mut params = base_create(group);
    params.push(p("LaunchTemplate.LaunchTemplateName", template));
    params.push(p("LaunchTemplate.Version", "1"));
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(status, 200, "the group must be created, got {status}: {body}");

    // (case, the selector the update's reference states, whether the update is served)
    let rows: &[(&str, &str, bool)] = &[
        ("the first version, whose interface states its index", "1", true),
        ("the second version, whose interface states none", "2", false),
        ("the newest version, which is that one", "$Latest", false),
        ("the default version, which is the first", "$Default", true),
    ];
    for (case, selector, served) in rows {
        let (status, body) = query(
            &router,
            "UpdateAutoScalingGroup",
            &borrowed(&[
                p("AutoScalingGroupName", group),
                p("LaunchTemplate.LaunchTemplateName", template),
                p("LaunchTemplate.Version", *selector),
            ]),
        )
        .await;
        if *served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to be served, got {status}: {body}"
            );
            assert_eq!(
                reported_launch_template_id(&router, group).await,
                template_id,
                "case {case:?}: the served update must leave the group on this template"
            );
            continue;
        }
        assert_refused(case, status, &body);
        assert_eq!(
            reported_launch_template_id(&router, group).await,
            template_id,
            "case {case:?}: the refused update must leave the group's reference as it was"
        );
    }
}

/// RULE: an instance refresh's desired configuration carries the same launch-template
/// reference, so the same rule holds over it and a refused refresh starts nothing.
#[tokio::test]
async fn a_refresh_requires_a_device_index_on_every_declared_interface() {
    let (router, _engine) = emulator();
    let held = "lt-device-index-refresh-held";
    create_template(
        &router,
        "the held template",
        held,
        &[&[("DeviceIndex", "0")]],
    )
    .await;
    let group = "asg-device-index-refresh";
    let mut params = base_create(group);
    params.push(p("LaunchTemplate.LaunchTemplateName", held));
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(status, 200, "the group must be created, got {status}: {body}");

    // Every refused row first: a refused refresh starts nothing, so the group is still free to
    // take the one served row that follows them — a group runs one refresh at a time.
    for (index, row) in ROWS.iter().enumerate().filter(|(_, row)| !row.served) {
        let template = format!("lt-device-index-refresh-{index}");
        create_template(&router, row.case, &template, row.interfaces).await;
        let (status, body) = start_refresh(&router, group, &template).await;
        assert_refused(row.case, status, &body);
    }

    // And the served side, driven once: a desired configuration whose every declared interface
    // states its index starts a refresh — so the rows above are refused for the index alone.
    let (index, row) = ROWS
        .iter()
        .enumerate()
        .find(|(_, row)| row.served && !row.interfaces.is_empty())
        .expect("the table must hold a served row declaring an interface");
    let template = format!("lt-device-index-refresh-{index}");
    create_template(&router, row.case, &template, row.interfaces).await;
    let (status, body) = start_refresh(&router, group, &template).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the refresh to start, got {status}: {body}",
        row.case
    );
    assert!(
        !tag_value(&body, "InstanceRefreshId").is_empty(),
        "case {:?}: a started refresh must report its id, got {body}",
        row.case
    );
}

/// Start one instance refresh whose desired configuration names `template`.
async fn start_refresh(
    router: &MultiServiceRouter,
    group: &str,
    template: &str,
) -> (u16, String) {
    query(
        router,
        "StartInstanceRefresh",
        &borrowed(&[
            p("AutoScalingGroupName", group),
            p(
                "DesiredConfiguration.LaunchTemplate.LaunchTemplateName",
                template,
            ),
        ]),
    )
    .await
}
