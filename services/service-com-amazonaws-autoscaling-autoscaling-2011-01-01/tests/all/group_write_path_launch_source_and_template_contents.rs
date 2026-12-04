// SPDX-License-Identifier: CC0-1.0

//! What the WRITE path of an Auto Scaling group takes a request against before it stores
//! anything: which launch source the request designates, what the launch template it points
//! the group at contains, and the unit the group's capacity is counted in.
//!
//! RULES under test, each driven over a table of inputs rather than over one recorded request:
//!
//! 1. DESIGNATION. A group launches from exactly one source, so a request designates at most
//!    one of the launch-source members its operation carries — `LaunchTemplate`,
//!    `LaunchConfigurationName`, `MixedInstancesPolicy`, and `InstanceId` where the operation
//!    has it. The rule is about the MEMBERS, so it is answered BEFORE any of the values is
//!    resolved against the account's state: a request designating two sources is refused for
//!    designating two, whether or not either of them resolves. The sentence names the members
//!    THAT operation carries, and nothing of the request. A create has to designate one (the
//!    group must launch from something); an update designating none leaves the group launching
//!    from the source it already has.
//!
//! 2. CONTENTS. A group is configured only against launch parameters a launch could be made
//!    from, so a request pointing one at a launch-template version whose AMI and instance type
//!    are built for different processor architectures is refused — with the owning service's
//!    own sentence for the pair — and NOTHING is stored: the group does not exist and the name
//!    it asked for stays free for the next create.
//!
//! 3. UNIT. "Amazon EC2 Auto Scaling supports `DesiredCapacityType` for attribute-based
//!    instance type selection only"
//!    (`smithy_query(query="doc",shape="CreateAutoScalingGroupType",member="DesiredCapacityType")`),
//!    so a group counting its capacity in an instance ATTRIBUTE — `vcpu` or `memory-mib` —
//!    needs a mixed instances policy stating `InstanceRequirements`; `units` counts the
//!    instances themselves and every group may use it.
//!
//! Every sentence asserted here is written out rather than taken from the implementation, and
//! every refusal is also shown to have changed nothing: the group a refused create asked for
//! does not exist, and a refused update leaves the group exactly as it was.
//!
//! Auto Scaling and Amazon EC2 are mounted on ONE engine and driven over their own wire
//! protocols — awsQuery and ec2Query — so every image, template and group is written and read
//! where a client writes and reads it.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2::state as ec2;

use crate::support::{borrowed, ec2_query, emulator, element_or_absent, p, query, tag_value,
    xml_unescape, REGION};

/// What the service answers a `CreateAutoScalingGroup` that does not designate exactly one
/// launch source: fixed text naming the four members that operation carries.
const CREATE_ONE_SOURCE: &str = "Valid requests must contain either LaunchTemplate, \
                                 LaunchConfigurationName, InstanceId or MixedInstancesPolicy \
                                 parameter.";

/// The same sentence for `UpdateAutoScalingGroup`, whose input carries no `InstanceId`.
const UPDATE_ONE_SOURCE: &str = "Valid requests must contain either LaunchTemplate, \
                                 LaunchConfigurationName or MixedInstancesPolicy parameter.";

/// The preamble the service opens a refusal of a launch template it cannot use with.
const INVALID_SOURCE: &str = "You must use a valid fully-formed launch template.";

/// The zone every group here places its instances in: the first of the Region's own catalog,
/// never written out.
fn zone() -> String {
    ec2::availability_zones_in_region(REGION)
        .first()
        .map(|zone| zone.zone_name.clone())
        .expect("the Region has Availability Zones")
}

/// Amazon EC2's own sentence for an AMI and an instance type whose architectures disagree,
/// after the preamble above — written out here rather than taken from either implementation.
fn architecture_message(type_architecture: &str, image_architecture: &str) -> String {
    format!(
        "{INVALID_SOURCE} The architecture '{type_architecture}' of the specified instance type \
         does not match the architecture '{image_architecture}' of the specified AMI. Specify an \
         instance type and an AMI that have matching architectures, and try again. You can use \
         'describe-instance-types' or 'describe-images' to discover the architecture of the \
         instance type or AMI."
    )
}

/// What the service answers a group counting its capacity in a unit its launch source cannot
/// be counted in.
fn capacity_unit_message(desired_capacity_type: &str) -> String {
    format!(
        "The DesiredCapacityType {desired_capacity_type} is only allowed in mixed instances \
         groups containing InstanceRequirements. Please include a MixedInstancesPolicy with \
         InstanceRequirements for your group and try again."
    )
}

/// Register one AMI of the account for `architecture` over Amazon EC2's own wire, and answer
/// the id that service minted for it.
async fn register_image(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    architecture: &str,
) -> String {
    let (status, body) = ec2_query(
        router,
        "RegisterImage",
        &[
            p("Name", name),
            p("Architecture", architecture),
            p("RootDeviceName", "/dev/xvda"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: RegisterImage for {name:?} expected 200, got {status}: {body}"
    );
    let image_id = tag_value(&body, "imageId");
    assert!(
        !image_id.is_empty(),
        "case {case:?}: RegisterImage must report the image's id, got {body}"
    );
    image_id
}

/// Create one launch template naming `image_id` and `instance_type`, over Amazon EC2's own
/// wire.
async fn create_launch_template(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    image_id: &str,
    instance_type: &str,
) {
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", image_id),
            p("LaunchTemplateData.InstanceType", instance_type),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate for {name:?} expected 200, got {status}: {body}"
    );
}

/// The members every group of this suite carries beside the ones a row is about: a group that
/// holds nothing, placed in the Region's first zone.
fn group_frame(name: &str) -> Vec<(String, String)> {
    vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "0"),
        p("DesiredCapacity", "0"),
        p("AvailabilityZones.member.1", zone()),
    ]
}

/// The code and the message of a refusal, for an assertion that reads both.
fn refusal(body: &str) -> (String, String) {
    (
        tag_value(body, "Code"),
        xml_unescape(&tag_value(body, "Message")),
    )
}

/// Whether the account holds a group under `name`, read through `DescribeAutoScalingGroups`.
async fn group_exists(router: &MultiServiceRouter, case: &str, name: &str) -> bool {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    element_or_absent(&body, "AutoScalingGroupName").is_some()
}

/// The launch template name the group reports it launches from.
async fn reported_template(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    tag_value(&body, "LaunchTemplateName")
}

/// One row of the designation table: which launch-source members the request states, and the
/// sentence it is refused with (`None` for a request the service carries out).
struct Designation {
    case: &'static str,
    /// `InstanceId`, which only the create carries.
    instance: bool,
    /// `LaunchConfigurationName`, naming a launch configuration the account does NOT hold —
    /// so a row that is refused for the MEMBERS is shown not to have been resolved.
    configuration: bool,
    /// `LaunchTemplate`, naming the template the account holds.
    template: bool,
    /// `MixedInstancesPolicy`, carrying that same template and one override.
    policy: bool,
    refused_with: Option<&'static str>,
}

/// The launch-source members of one row, as wire parameters.
fn designation_params(row: &Designation, template: &str) -> Vec<(String, String)> {
    let mut params: Vec<(String, String)> = Vec::new();
    if row.instance {
        params.push(p("InstanceId", "i-00000000000000001"));
    }
    if row.configuration {
        params.push(p("LaunchConfigurationName", "absent-launch-configuration"));
    }
    if row.template {
        params.push(p("LaunchTemplate.LaunchTemplateName", template));
    }
    if row.policy {
        params.push(p(
            "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.LaunchTemplateName",
            template,
        ));
        params.push(p(
            "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.InstanceType",
            "t3.micro",
        ));
    }
    params
}

/// A request designating no single launch source is refused for the MEMBERS it states, with
/// the sentence naming the members its own operation carries — before any of those values is
/// resolved against the account's state, so a launch configuration that does not exist is
/// never what such a request is told about.
#[tokio::test]
async fn a_write_designates_one_launch_source_before_any_of_them_is_resolved() {
    let case = "the launch source a request designates";
    let (router, _engine) = emulator();
    let image_id = register_image(&router, case, "designation-image", "x86_64").await;
    create_launch_template(&router, case, "designation-template", &image_id, "t3.micro").await;

    let rows = [
        Designation {
            case: "a create designating nothing at all",
            instance: false,
            configuration: false,
            template: false,
            policy: false,
            refused_with: Some(CREATE_ONE_SOURCE),
        },
        Designation {
            case: "a create designating a launch template alone",
            instance: false,
            configuration: false,
            template: true,
            policy: false,
            refused_with: None,
        },
        Designation {
            case: "a create designating a mixed instances policy alone",
            instance: false,
            configuration: false,
            template: false,
            policy: true,
            refused_with: None,
        },
        Designation {
            case: "a create designating a template beside a launch configuration that does not \
                   exist",
            instance: false,
            configuration: true,
            template: true,
            policy: false,
            refused_with: Some(CREATE_ONE_SOURCE),
        },
        Designation {
            case: "a create designating a template and a policy",
            instance: false,
            configuration: false,
            template: true,
            policy: true,
            refused_with: Some(CREATE_ONE_SOURCE),
        },
        Designation {
            case: "a create designating an instance and a template",
            instance: true,
            configuration: false,
            template: true,
            policy: false,
            refused_with: Some(CREATE_ONE_SOURCE),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("designation-create-{index}");
        let mut params = group_frame(&name);
        params.extend(designation_params(row, "designation-template"));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        match row.refused_with {
            Some(message) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected 400, got {status}: {body}"
                );
                assert_eq!(
                    refusal(&body),
                    ("ValidationError".to_string(), message.to_string()),
                    "case {case:?}: expected the sentence naming this operation's launch-source \
                     members, got {body}"
                );
                assert!(
                    !group_exists(&router, case, &name).await,
                    "case {case:?}: a refused create must leave no group behind"
                );
            }
            None => assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {body}"
            ),
        }
    }

    // The same rule over the UPDATE, whose input carries no `InstanceId` and whose sentence
    // therefore names three members. The group it is asked of exists and launches from the
    // template, so every refusal below is about the request's own members.
    let held = "designation-update-group";
    let mut params = group_frame(held);
    params.push(p("LaunchTemplate.LaunchTemplateName", "designation-template"));
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group an update is asked of must be created, got {status}: {body}"
    );

    let updates = [
        Designation {
            case: "an update designating nothing, which keeps the group's own source",
            instance: false,
            configuration: false,
            template: false,
            policy: false,
            refused_with: None,
        },
        Designation {
            case: "an update designating a launch template alone",
            instance: false,
            configuration: false,
            template: true,
            policy: false,
            refused_with: None,
        },
        Designation {
            case: "an update designating a mixed instances policy alone",
            instance: false,
            configuration: false,
            template: false,
            policy: true,
            refused_with: None,
        },
        Designation {
            case: "an update designating a template beside a launch configuration that does not \
                   exist",
            instance: false,
            configuration: true,
            template: true,
            policy: false,
            refused_with: Some(UPDATE_ONE_SOURCE),
        },
        Designation {
            case: "an update designating a policy beside a launch configuration that does not \
                   exist",
            instance: false,
            configuration: true,
            template: false,
            policy: true,
            refused_with: Some(UPDATE_ONE_SOURCE),
        },
        Designation {
            case: "an update designating a template and a policy",
            instance: false,
            configuration: false,
            template: true,
            policy: true,
            refused_with: Some(UPDATE_ONE_SOURCE),
        },
    ];

    for row in &updates {
        let case = row.case;
        let mut params = vec![p("AutoScalingGroupName", held), p("MinSize", "0")];
        params.extend(designation_params(row, "designation-template"));
        let (status, body) = query(&router, "UpdateAutoScalingGroup", &borrowed(&params)).await;
        match row.refused_with {
            Some(message) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected 400, got {status}: {body}"
                );
                assert_eq!(
                    refusal(&body),
                    ("ValidationError".to_string(), message.to_string()),
                    "case {case:?}: expected the sentence naming this operation's launch-source \
                     members, got {body}"
                );
            }
            None => assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {body}"
            ),
        }
    }

    // And an update designating ONE source resolves it: the single launch configuration it
    // names is looked up, and a name the account holds none under is reported as that.
    let (status, body) = query(
        &router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", held),
            ("LaunchConfigurationName", "absent-launch-configuration"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a single launch source that resolves to nothing is refused, got \
         {status}: {body}"
    );
    let (code, message) = refusal(&body);
    assert_eq!(
        code, "ValidationError",
        "case {case:?}: expected ValidationError, got {body}"
    );
    assert!(
        message.contains("absent-launch-configuration"),
        "case {case:?}: a designation that RESOLVES to nothing names the value it could not \
         resolve, got {message:?}"
    );
}

/// One row of the architecture table: how the launch source states the pair, and the
/// architecture of the instance type the refusal names (`None` for a pair that agrees).
struct Pairing {
    case: &'static str,
    image_architecture: &'static str,
    instance_type: &'static str,
    /// Whether the group states the type through a mixed instances policy OVERRIDE instead of
    /// through the version's own `InstanceType`.
    through_an_override: bool,
    refused_as: Option<&'static str>,
}

/// A group is configured only against a launch template whose AMI the instance type it would
/// launch can run: a request pairing them across architectures is refused with the owning
/// service's own sentence for the pair, and stores nothing — the name stays free, and the
/// agreeing request that follows it is served.
#[tokio::test]
async fn a_group_is_configured_only_against_an_ami_its_instance_type_runs() {
    let rows = [
        Pairing {
            case: "a 64-bit x86 AMI on a 64-bit x86 type",
            image_architecture: "x86_64",
            instance_type: "t3.micro",
            through_an_override: false,
            refused_as: None,
        },
        Pairing {
            case: "a 64-bit Arm AMI on a 64-bit Arm type",
            image_architecture: "arm64",
            instance_type: "t4g.micro",
            through_an_override: false,
            refused_as: None,
        },
        Pairing {
            case: "a 32-bit AMI on a type that still runs one",
            image_architecture: "i386",
            instance_type: "t2.micro",
            through_an_override: false,
            refused_as: None,
        },
        Pairing {
            case: "a 64-bit x86 AMI on a 64-bit Arm type",
            image_architecture: "x86_64",
            instance_type: "t4g.micro",
            through_an_override: false,
            refused_as: Some("arm64"),
        },
        Pairing {
            case: "a 64-bit Arm AMI on a 64-bit x86 type",
            image_architecture: "arm64",
            instance_type: "m5.large",
            through_an_override: false,
            refused_as: Some("x86_64"),
        },
        Pairing {
            case: "a 32-bit AMI on a type that does not run one",
            image_architecture: "i386",
            instance_type: "t3.micro",
            through_an_override: false,
            refused_as: Some("x86_64"),
        },
        Pairing {
            case: "a mixed instances policy whose override names a type of another \
                   architecture",
            image_architecture: "x86_64",
            instance_type: "t4g.micro",
            through_an_override: true,
            refused_as: Some("arm64"),
        },
        Pairing {
            case: "a mixed instances policy whose override names a type the AMI runs",
            image_architecture: "arm64",
            instance_type: "t4g.micro",
            through_an_override: true,
            refused_as: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // One emulator per row: each row is its own account, so the templates of one row
        // never explain another's.
        let (router, _engine) = emulator();
        let image_id = register_image(&router, case, "pairing-image", row.image_architecture).await;
        // The version names the row's type when the group takes its type from the template,
        // and the type the AMI runs when the override names it instead.
        let version_type = if row.through_an_override {
            row.image_architecture_type()
        } else {
            row.instance_type
        };
        create_launch_template(&router, case, "pairing-template", &image_id, version_type).await;

        let name = format!("pairing-group-{index}");
        let mut params = group_frame(&name);
        if row.through_an_override {
            params.push(p(
                "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.\
                 LaunchTemplateName",
                "pairing-template",
            ));
            params.push(p(
                "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.InstanceType",
                row.instance_type,
            ));
        } else {
            params.push(p("LaunchTemplate.LaunchTemplateName", "pairing-template"));
        }
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;

        match row.refused_as {
            Some(type_architecture) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected 400, got {status}: {body}"
                );
                assert_eq!(
                    refusal(&body),
                    (
                        "ValidationError".to_string(),
                        architecture_message(type_architecture, row.image_architecture),
                    ),
                    "case {case:?}: expected the owning service's sentence for the pair, got \
                     {body}"
                );
                assert!(
                    !group_exists(&router, case, &name).await,
                    "case {case:?}: a refused create must leave no group behind"
                );
                // And the name it asked for is still FREE: the create that follows it, against
                // a template whose pair agrees, is served.
                let agreeing = register_image(&router, case, "pairing-repair", "x86_64").await;
                create_launch_template(
                    &router,
                    case,
                    "pairing-repaired-template",
                    &agreeing,
                    "t3.micro",
                )
                .await;
                let mut repaired = group_frame(&name);
                repaired.push(p(
                    "LaunchTemplate.LaunchTemplateName",
                    "pairing-repaired-template",
                ));
                let (status, body) =
                    query(&router, "CreateAutoScalingGroup", &borrowed(&repaired)).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the name a refused create asked for must stay free, got \
                     {status}: {body}"
                );
                assert_eq!(
                    reported_template(&router, case, &name).await,
                    "pairing-repaired-template",
                    "case {case:?}: the group must launch from the template that was accepted"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200, got {status}: {body}"
                );
                assert_eq!(
                    reported_template(&router, case, &name).await,
                    "pairing-template",
                    "case {case:?}: the group must read back the template it was created \
                     against"
                );
            }
        }
    }
}

impl Pairing {
    /// A type the row's AMI runs, for the version a group whose OVERRIDE states the type is
    /// created against.
    fn image_architecture_type(&self) -> &'static str {
        match self.image_architecture {
            "arm64" => "t4g.micro",
            "i386" => "t2.micro",
            _ => "t3.micro",
        }
    }
}

/// An UPDATE is held to the same pairing rule, and a refused one changes nothing: the group
/// keeps the launch template it already had.
#[tokio::test]
async fn an_update_onto_an_ami_the_type_cannot_run_leaves_the_group_as_it_was() {
    let case = "a group moved onto a template whose pair disagrees";
    let (router, _engine) = emulator();
    let x86 = register_image(&router, case, "update-x86-image", "x86_64").await;
    let arm = register_image(&router, case, "update-arm-image", "arm64").await;
    create_launch_template(&router, case, "update-agreeing", &x86, "t3.micro").await;
    create_launch_template(&router, case, "update-disagreeing", &arm, "m5.large").await;

    let name = "update-pairing-group";
    let mut params = group_frame(name);
    params.push(p("LaunchTemplate.LaunchTemplateName", "update-agreeing"));
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group must be created, got {status}: {body}"
    );

    let (status, body) = query(
        &router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", name),
            ("LaunchTemplate.LaunchTemplateName", "update-disagreeing"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status}: {body}"
    );
    assert_eq!(
        refusal(&body),
        (
            "ValidationError".to_string(),
            architecture_message("x86_64", "arm64"),
        ),
        "case {case:?}: expected the owning service's sentence for the pair, got {body}"
    );
    assert_eq!(
        reported_template(&router, case, name).await,
        "update-agreeing",
        "case {case:?}: a refused update must leave the group launching from what it had"
    );
}

/// One row of the capacity-unit table: the unit the group counts in, how its launch source
/// picks the instance types, and whether the request is carried out.
struct Unit {
    case: &'static str,
    /// `DesiredCapacityType`, or `None` for a request that states none.
    unit: Option<&'static str>,
    /// How the group states what it launches: a launch template alone, a policy whose
    /// override names a type, or a policy whose override states requirements.
    source: Source,
    accepted: bool,
}

/// How a row's group states what it launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// A launch template alone, which names the type outright.
    Template,
    /// A mixed instances policy whose override names the type outright.
    OverrideType,
    /// A mixed instances policy whose override states `InstanceRequirements`, which is the
    /// attribute-based selection the units other than `units` are counted from.
    Requirements,
}

/// A group counts its capacity in an instance ATTRIBUTE only where its launch source selects
/// instance types by attributes; the unit that counts the instances themselves is open to
/// every group, and an accepted unit is read back off the group.
#[tokio::test]
async fn a_capacity_unit_that_counts_an_attribute_needs_attribute_based_selection() {
    let case = "the unit a group counts its capacity in";
    let (router, _engine) = emulator();
    let image_id = register_image(&router, case, "unit-image", "x86_64").await;
    create_launch_template(&router, case, "unit-template", &image_id, "m5.large").await;

    let rows = [
        Unit {
            case: "no unit at all, which counts instances",
            unit: None,
            source: Source::Template,
            accepted: true,
        },
        Unit {
            case: "the instance-counting unit on a launch template",
            unit: Some("units"),
            source: Source::Template,
            accepted: true,
        },
        Unit {
            case: "the instance-counting unit on a policy stating requirements",
            unit: Some("units"),
            source: Source::Requirements,
            accepted: true,
        },
        Unit {
            case: "vCPUs on a launch template alone",
            unit: Some("vcpu"),
            source: Source::Template,
            accepted: false,
        },
        Unit {
            case: "vCPUs on a policy whose override names the type",
            unit: Some("vcpu"),
            source: Source::OverrideType,
            accepted: false,
        },
        Unit {
            case: "vCPUs on a policy stating requirements",
            unit: Some("vcpu"),
            source: Source::Requirements,
            accepted: true,
        },
        Unit {
            case: "memory on a launch template alone",
            unit: Some("memory-mib"),
            source: Source::Template,
            accepted: false,
        },
        Unit {
            case: "memory on a policy stating requirements",
            unit: Some("memory-mib"),
            source: Source::Requirements,
            accepted: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("unit-group-{index}");
        let mut params = group_frame(&name);
        match row.source {
            Source::Template => {
                params.push(p("LaunchTemplate.LaunchTemplateName", "unit-template"));
            }
            Source::OverrideType => {
                params.push(p(
                    "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.\
                     LaunchTemplateName",
                    "unit-template",
                ));
                params.push(p(
                    "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.InstanceType",
                    "m5.large",
                ));
            }
            Source::Requirements => {
                params.push(p(
                    "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.\
                     LaunchTemplateName",
                    "unit-template",
                ));
                params.push(p(
                    "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.\
                     InstanceRequirements.VCpuCount.Min",
                    "2",
                ));
                params.push(p(
                    "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.\
                     InstanceRequirements.MemoryMiB.Min",
                    "1024",
                ));
            }
        }
        if let Some(unit) = row.unit {
            params.push(p("DesiredCapacityType", unit));
        }
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        if row.accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {body}"
            );
            let reported = {
                let (status, body) = query(
                    &router,
                    "DescribeAutoScalingGroups",
                    &[("AutoScalingGroupNames.member.1", name.as_str())],
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
                );
                element_or_absent(&body, "DesiredCapacityType").map(str::to_string)
            };
            assert_eq!(
                reported.as_deref(),
                row.unit,
                "case {case:?}: the group must read back the unit it was created with"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status}: {body}"
            );
            assert_eq!(
                refusal(&body),
                (
                    "ValidationError".to_string(),
                    capacity_unit_message(row.unit.expect("a refused row states a unit")),
                ),
                "case {case:?}: expected the sentence for the unit, got {body}"
            );
            assert!(
                !group_exists(&router, case, &name).await,
                "case {case:?}: a refused create must leave no group behind"
            );
        }
    }

    // The same rule over the UPDATE, against the configuration it leaves the group with: the
    // unit is refused for a group whose launch source names its types, and taken for one whose
    // policy states the requirements.
    let plain = "unit-update-plain";
    let mut params = group_frame(plain);
    params.push(p("LaunchTemplate.LaunchTemplateName", "unit-template"));
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group an update is asked of must be created, got {status}: {body}"
    );
    let (status, body) = query(
        &router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", plain),
            ("DesiredCapacityType", "vcpu"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: an update counting a plain group in vCPUs is refused, got {status}: \
         {body}"
    );
    assert_eq!(
        refusal(&body),
        ("ValidationError".to_string(), capacity_unit_message("vcpu")),
        "case {case:?}: expected the sentence for the unit, got {body}"
    );

    let selected = "unit-update-requirements";
    let mut params = group_frame(selected);
    params.push(p(
        "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.LaunchTemplateName",
        "unit-template",
    ));
    params.push(p(
        "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.InstanceRequirements.VCpuCount.\
         Min",
        "2",
    ));
    params.push(p(
        "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1.InstanceRequirements.MemoryMiB.\
         Min",
        "1024",
    ));
    let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the group an update is asked of must be created, got {status}: {body}"
    );
    let (status, body) = query(
        &router,
        "UpdateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", selected),
            ("DesiredCapacityType", "vcpu"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: an update counting an attribute-selected group in vCPUs is served, got \
         {status}: {body}"
    );
    let (status, body) = query(
        &router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", selected)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    assert_eq!(
        element_or_absent(&body, "DesiredCapacityType"),
        Some("vcpu"),
        "case {case:?}: the group must read back the unit the update left it counting in"
    );
}
