// SPDX-License-Identifier: CC0-1.0

//! The launch source a described group projects: the one its LAST ACCEPTED write stated, and
//! nothing of what that write replaced.
//!
//! RULE: a read of an Auto Scaling group projects the launch configuration the last accepted
//! `CreateAutoScalingGroup`/`UpdateAutoScalingGroup` stated. `MixedInstancesPolicy.LaunchTemplate`
//! carries its overrides as a LIST (`smithy_query(query="shape",shape="Overrides")`), so a read
//! reports one `member` per override the request supplied, in the order it supplied them, each
//! carrying exactly the members that request wrote — and the two ways an override states its
//! types are alternatives: "if you specify `InstanceRequirements`, you can't specify
//! `InstanceType`" (`LaunchTemplateOverrides$InstanceRequirements`), so no projected override
//! ever carries both. A write that states a policy states the WHOLE policy: the overrides the
//! group held before it are gone, not merged into it. The same holds of the launch-template
//! reference beside it: the group reports the template and the version selector its last write
//! named, so a re-point is visible on the next read and a version created in Amazon EC2
//! afterwards moves nothing the group reports
//! (`tests/all/launch_template_reference_version_selector.rs` is the selector dimension of that
//! member; this suite is the SUCCESSIVE-WRITES dimension of it).
//!
//! The `InstancesDistribution` members a request leaves out are the defaults their own
//! documentation states, `OnDemandAllocationStrategy` being `prioritized` — "the default value
//! for Auto Scaling groups that don't specify InstanceRequirements" — and `lowest-price` for a
//! policy whose overrides do
//! (`smithy_query(query="doc",shape="InstancesDistribution",member="OnDemandAllocationStrategy")`).
//! Which value each of that structure's other members defaults to is the subject of
//! `tests/all/mixed_instances_policy_defaults.rs`; which values its members admit at all is
//! `tests/all/mixed_instances_policy_member_values.rs`.
//!
//! The rows below differ along what the rule generalises over: the COUNT of overrides (one, two,
//! three), the FORM of each (a type named outright, a weighted type, attribute-based
//! requirements, a type launching from a launch template of the override's own), their ORDER (the
//! same pair of types both ways round), which operation wrote them, and — for the replacement
//! table — which policy the group held before the write. Every row goes over the awsQuery wire
//! through one router, with Amazon EC2 on the same engine so the launch templates are the
//! account's own.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, ec2_query, element_body, element_or_absent, emulator,
    list_members, p, query, tag_value,
};

/// The launch template every policy here launches from, created over Amazon EC2's own wire.
const POLICY_TEMPLATE: &str = "lt-projection-policy";

/// A second template, for the row whose override launches from one of its own: "some instance
/// types might require a launch template with a different AMI"
/// (`LaunchTemplateOverrides$LaunchTemplateSpecification`).
const OVERRIDE_TEMPLATE: &str = "lt-projection-override";

/// The zone every group here places its instances in.
const ZONE: &str = "us-west-2a";

/// The two `OnDemandAllocationStrategy` defaults, each spelled as its own member documents it.
const PRIORITIZED: &str = "prioritized";
const LOWEST_PRICE: &str = "lowest-price";

/// How one override states the instance types it launches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `InstanceType` alone, naming a type Amazon EC2's own catalog publishes.
    Named(&'static str),
    /// `InstanceType` beside the capacity units one instance of it provides
    /// (`LaunchTemplateOverrides$WeightedCapacity`).
    Weighted(&'static str, &'static str),
    /// `InstanceRequirements` instead of a type: its two required members, `VCpuCount.Min` and
    /// `MemoryMiB.Min`.
    Requirements(&'static str, &'static str),
    /// `InstanceType` beside the launch template this override launches from, named by the name
    /// Amazon EC2 holds it under.
    NamedFromTemplate(&'static str, &'static str),
}

impl Form {
    /// The request parameters this override contributes, under the override's own prefix.
    fn params(self, prefix: &str) -> Vec<(String, String)> {
        match self {
            Self::Named(instance_type) => {
                vec![p(&format!("{prefix}.InstanceType"), instance_type)]
            }
            Self::Weighted(instance_type, weight) => vec![
                p(&format!("{prefix}.InstanceType"), instance_type),
                p(&format!("{prefix}.WeightedCapacity"), weight),
            ],
            Self::Requirements(vcpus, memory) => vec![
                p(&format!("{prefix}.InstanceRequirements.VCpuCount.Min"), vcpus),
                p(&format!("{prefix}.InstanceRequirements.MemoryMiB.Min"), memory),
            ],
            Self::NamedFromTemplate(instance_type, template) => vec![
                p(&format!("{prefix}.InstanceType"), instance_type),
                p(
                    &format!("{prefix}.LaunchTemplateSpecification.LaunchTemplateName"),
                    template,
                ),
            ],
        }
    }

    /// What a read of the group must report for this override: the members the request wrote,
    /// and no others.
    fn projected(self) -> Projected {
        match self {
            Self::Named(instance_type) => Projected {
                instance_type: Some(instance_type.to_string()),
                ..Projected::default()
            },
            Self::Weighted(instance_type, weight) => Projected {
                instance_type: Some(instance_type.to_string()),
                weighted_capacity: Some(weight.to_string()),
                ..Projected::default()
            },
            Self::Requirements(vcpus, memory) => Projected {
                vcpu_count_min: Some(vcpus.to_string()),
                memory_mib_min: Some(memory.to_string()),
                ..Projected::default()
            },
            Self::NamedFromTemplate(instance_type, template) => Projected {
                instance_type: Some(instance_type.to_string()),
                launch_template_name: Some(template.to_string()),
                ..Projected::default()
            },
        }
    }
}

/// One override as a read of the group reports it. `None` is a member the answer leaves absent,
/// which is not the same as one carrying the empty string.
#[derive(Debug, Default, PartialEq, Eq)]
struct Projected {
    instance_type: Option<String>,
    weighted_capacity: Option<String>,
    vcpu_count_min: Option<String>,
    memory_mib_min: Option<String>,
    launch_template_name: Option<String>,
}

/// One row of the projection table: the overrides the policy states, and the allocation strategy
/// the group then runs under when the request states none.
struct Row {
    case: &'static str,
    overrides: &'static [Form],
    expected_on_demand_allocation_strategy: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "two overrides naming their instance types",
        overrides: &[Form::Named("t3.micro"), Form::Named("t3a.micro")],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Row {
        case: "the same two instance types in the other order",
        overrides: &[Form::Named("t3a.micro"), Form::Named("t3.micro")],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Row {
        case: "one override alone",
        overrides: &[Form::Named("m5.large")],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Row {
        case: "three overrides, each carrying its own weight",
        overrides: &[
            Form::Weighted("t3.micro", "1"),
            Form::Weighted("m5.large", "2"),
            Form::Weighted("c5.large", "4"),
        ],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Row {
        case: "one override choosing its types by attributes",
        overrides: &[Form::Requirements("2", "1024")],
        expected_on_demand_allocation_strategy: LOWEST_PRICE,
    },
    Row {
        case: "two overrides, each with its own set of instance requirements",
        overrides: &[
            Form::Requirements("2", "1024"),
            Form::Requirements("4", "8192"),
        ],
        expected_on_demand_allocation_strategy: LOWEST_PRICE,
    },
    Row {
        case: "an override launching from a launch template of its own",
        overrides: &[
            Form::Named("t3.micro"),
            Form::NamedFromTemplate("m5.large", OVERRIDE_TEMPLATE),
        ],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
];

/// One row of the replacement table: the policy the group is given first, then the policy that
/// replaces it, and the allocation strategy the group runs under afterwards.
struct Replacement {
    case: &'static str,
    first: &'static [Form],
    then: &'static [Form],
    expected_on_demand_allocation_strategy: &'static str,
}

const REPLACEMENTS: &[Replacement] = &[
    Replacement {
        case: "an attribute-based policy replaced by two named instance types",
        first: &[Form::Requirements("2", "1024")],
        then: &[Form::Named("t3.micro"), Form::Named("t3a.micro")],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Replacement {
        case: "two named instance types replaced by one attribute-based override",
        first: &[Form::Named("t3.micro"), Form::Named("t3a.micro")],
        then: &[Form::Requirements("2", "1024")],
        expected_on_demand_allocation_strategy: LOWEST_PRICE,
    },
    Replacement {
        case: "three overrides replaced by one",
        first: &[
            Form::Weighted("t3.micro", "1"),
            Form::Weighted("m5.large", "2"),
            Form::Weighted("c5.large", "4"),
        ],
        then: &[Form::Named("m5.large")],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Replacement {
        case: "one override replaced by three",
        first: &[Form::Named("t3.micro")],
        then: &[
            Form::Weighted("t3.micro", "1"),
            Form::Weighted("m5.large", "2"),
            Form::Weighted("c5.large", "4"),
        ],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
    Replacement {
        case: "the same two instance types, reordered",
        first: &[Form::Named("t3.micro"), Form::Named("t3a.micro")],
        then: &[Form::Named("t3a.micro"), Form::Named("t3.micro")],
        expected_on_demand_allocation_strategy: PRIORITIZED,
    },
];

/// The policy parameters one set of overrides is written with: the launch template the policy
/// launches from, and one numbered override per entry — the spelling an awsQuery client sends a
/// list in.
fn policy_params(overrides: &[Form]) -> Vec<(String, String)> {
    let mut params = vec![p(
        "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.LaunchTemplateName",
        POLICY_TEMPLATE,
    )];
    for (index, form) in overrides.iter().enumerate() {
        let prefix = format!(
            "MixedInstancesPolicy.LaunchTemplate.Overrides.member.{}",
            index + 1
        );
        params.extend(form.params(&prefix));
    }
    params
}

/// The overrides one group reports, read back through `DescribeAutoScalingGroups`, beside the
/// `OnDemandAllocationStrategy` it reports with them.
async fn reported_policy(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
) -> (Vec<Projected>, String) {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups must answer 200, got {status}: {body}"
    );
    let policy = element_body(&body, "MixedInstancesPolicy").unwrap_or_else(|| {
        panic!("case {case:?}: the group must report the policy it launches from, got {body}")
    });
    let projected = list_members(policy, "Overrides")
        .into_iter()
        .map(|member| Projected {
            instance_type: element_or_absent(member, "InstanceType").map(str::to_string),
            weighted_capacity: element_or_absent(member, "WeightedCapacity").map(str::to_string),
            vcpu_count_min: element_or_absent(member, "VCpuCount")
                .map(|vcpus| tag_value(vcpus, "Min")),
            memory_mib_min: element_or_absent(member, "MemoryMiB")
                .map(|memory| tag_value(memory, "Min")),
            launch_template_name: element_or_absent(member, "LaunchTemplateSpecification")
                .map(|specification| tag_value(specification, "LaunchTemplateName")),
        })
        .collect();
    (projected, tag_value(policy, "OnDemandAllocationStrategy"))
}

/// Assert one group projects exactly the overrides `overrides` states, in that order, under
/// `strategy`.
fn assert_projection(
    case: &str,
    overrides: &[Form],
    strategy: &str,
    reported: &(Vec<Projected>, String),
) {
    let expected: Vec<Projected> = overrides.iter().map(|form| form.projected()).collect();
    assert_eq!(
        reported.0, expected,
        "case {case:?}: expected the group to project {} override(s) as {expected:?}, got {:?}",
        expected.len(),
        reported.0
    );
    for projected in &reported.0 {
        assert!(
            !(projected.instance_type.is_some() && projected.vcpu_count_min.is_some()),
            "case {case:?}: an override states its types one way or the other, never both, got \
             {projected:?}"
        );
    }
    assert_eq!(
        reported.1, strategy,
        "case {case:?}: expected OnDemandAllocationStrategy {strategy:?}, got {:?}",
        reported.1
    );
}

/// Create the two launch templates the rows here launch from, over Amazon EC2's own wire.
async fn seed_templates(router: &MultiServiceRouter) {
    create_launch_template(router, POLICY_TEMPLATE).await;
    create_launch_template(router, OVERRIDE_TEMPLATE).await;
}

/// The size members every group here is created with: a group that launches nothing, so what it
/// PROJECTS is what this suite is about.
fn group_size(name: &str) -> Vec<(String, String)> {
    vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "3"),
        p("AvailabilityZones.member.1", ZONE),
    ]
}

/// RULE: a group CREATED with a mixed instances policy projects every override that create
/// supplied, as its own list member and in the order supplied.
#[tokio::test]
async fn a_created_group_projects_every_override_it_was_given() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        seed_templates(&router).await;
        let name = "asg-projection-create";

        let mut params = group_size(name);
        params.extend(policy_params(row.overrides));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateAutoScalingGroup must answer 200, got {status}: {body}"
        );

        let reported = reported_policy(&router, case, name).await;
        assert_projection(
            case,
            row.overrides,
            row.expected_on_demand_allocation_strategy,
            &reported,
        );
    }
}

/// RULE, of the other writer of a group's launch source: a group UPDATED onto a mixed instances
/// policy projects every override that update supplied.
#[tokio::test]
async fn an_updated_group_projects_every_override_it_was_given() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        seed_templates(&router).await;
        let name = "asg-projection-update";

        let mut params = group_size(name);
        params.push(p("LaunchTemplate.LaunchTemplateName", POLICY_TEMPLATE));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the group the update drives must be created, got {status}: {body}"
        );

        let mut params = vec![p("AutoScalingGroupName", name)];
        params.extend(policy_params(row.overrides));
        let (status, body) = query(&router, "UpdateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateAutoScalingGroup must answer 200, got {status}: {body}"
        );

        let reported = reported_policy(&router, case, name).await;
        assert_projection(
            case,
            row.overrides,
            row.expected_on_demand_allocation_strategy,
            &reported,
        );
    }
}

/// RULE: a write that states a mixed instances policy states the WHOLE policy — the group
/// projects the overrides that write supplied and none of the ones it replaced, and the
/// allocation strategy follows the policy now in force.
#[tokio::test]
async fn a_policy_write_replaces_the_policy_the_group_held() {
    for replacement in REPLACEMENTS {
        let case = replacement.case;
        let (router, _engine) = emulator();
        seed_templates(&router).await;
        let name = "asg-projection-replaced";

        let mut params = group_size(name);
        params.extend(policy_params(replacement.first));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the create that gives the group its first policy must answer 200, \
             got {status}: {body}"
        );
        let before = reported_policy(&router, case, name).await;
        assert_eq!(
            before.0.len(),
            replacement.first.len(),
            "case {case:?}: the group must start on the first policy's {} override(s), got {:?}",
            replacement.first.len(),
            before.0
        );

        let mut params = vec![p("AutoScalingGroupName", name)];
        params.extend(policy_params(replacement.then));
        let (status, body) = query(&router, "UpdateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the update that replaces it must answer 200, got {status}: {body}"
        );

        let reported = reported_policy(&router, case, name).await;
        assert_projection(
            case,
            replacement.then,
            replacement.expected_on_demand_allocation_strategy,
            &reported,
        );
    }
}

/// Where a group under test carries the launch-template reference whose version is re-pointed.
#[derive(Debug, Clone, Copy)]
enum Carried {
    /// The group's own `LaunchTemplate`.
    Own,
    /// The launch template its `MixedInstancesPolicy` launches from.
    MixedPolicy,
}

impl Carried {
    /// The parameter prefix the specification's members are sent under.
    fn prefix(self) -> &'static str {
        match self {
            Self::Own => "LaunchTemplate",
            Self::MixedPolicy => "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification",
        }
    }

    /// The element a read reports that specification as.
    fn element(self) -> &'static str {
        match self {
            Self::Own => "LaunchTemplate",
            Self::MixedPolicy => "LaunchTemplateSpecification",
        }
    }

    /// The template this carrier's group launches from, one per carrier so each row's template
    /// holds only the versions that row created.
    fn template(self) -> &'static str {
        match self {
            Self::Own => "lt-version-own",
            Self::MixedPolicy => "lt-version-policy",
        }
    }
}

/// RULE: the launch-template version a group reports is the one its last accepted write named —
/// a version Amazon EC2 gains afterwards moves nothing, and a write that re-points the group is
/// visible on the very next read.
#[tokio::test]
async fn a_group_reports_the_template_version_its_last_write_named() {
    for carried in [Carried::Own, Carried::MixedPolicy] {
        let case = carried.template();
        let (router, _engine) = emulator();
        let (template_id, first_version) = create_launch_template(&router, case).await;

        let mut params = group_size("asg-version-projection");
        params.push(p(
            &format!("{}.LaunchTemplateId", carried.prefix()),
            template_id.clone(),
        ));
        params.push(p(
            &format!("{}.Version", carried.prefix()),
            first_version.clone(),
        ));
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateAutoScalingGroup must answer 200, got {status}: {body}"
        );
        let mut pinned = first_version;
        let reported = reported_version(&router, case, carried).await;
        assert_eq!(
            reported, pinned,
            "case {case:?}: the created group must report the version it was pointed at, \
             expected {pinned:?}, got {reported:?}"
        );

        // Two further versions, each created in Amazon EC2 and then pointed at: the read must
        // follow the group's own write, not the template's newest version and not the version
        // the group held before it.
        for round in 1..=2 {
            let next = add_version(&router, case, &template_id).await;
            assert_ne!(
                next, pinned,
                "case {case:?} round {round}: Amazon EC2 must assign the new version a number of \
                 its own, got {next:?} beside {pinned:?}"
            );
            let reported = reported_version(&router, case, carried).await;
            assert_eq!(
                reported, pinned,
                "case {case:?} round {round}: a version the template gained moves nothing the \
                 group reports, expected {pinned:?}, got {reported:?}"
            );

            let mut params = vec![p("AutoScalingGroupName", "asg-version-projection")];
            params.push(p(
                &format!("{}.LaunchTemplateId", carried.prefix()),
                template_id.clone(),
            ));
            params.push(p(&format!("{}.Version", carried.prefix()), next.clone()));
            let (status, body) = query(&router, "UpdateAutoScalingGroup", &borrowed(&params)).await;
            assert_eq!(
                status, 200,
                "case {case:?} round {round}: UpdateAutoScalingGroup must answer 200, got \
                 {status}: {body}"
            );
            let reported = reported_version(&router, case, carried).await;
            assert_eq!(
                reported, next,
                "case {case:?} round {round}: the re-pointed group must report the version its \
                 update named, expected {next:?}, got {reported:?}"
            );
            pinned = next;
        }
    }
}

/// The `Version` the group reports, read inside the specification it belongs to.
async fn reported_version(router: &MultiServiceRouter, case: &str, carried: Carried) -> String {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", "asg-version-projection")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups must answer 200, got {status}: {body}"
    );
    let specification = element_body(&body, carried.element()).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the group to report a {} element, got {body}",
            carried.element()
        )
    });
    tag_value(specification, "Version")
}

/// Add one version to the template over Amazon EC2's own wire and answer the number THAT service
/// assigned it — never one this suite writes out.
async fn add_version(router: &MultiServiceRouter, case: &str, launch_template_id: &str) -> String {
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplateVersion",
        &[
            p("LaunchTemplateId", launch_template_id),
            p("LaunchTemplateData.ImageId", "ami-0123456789abcdef1"),
            p("LaunchTemplateData.InstanceType", "t3.small"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion must answer 200, got {status}: {body}"
    );
    let version = tag_value(&body, "versionNumber");
    assert!(
        !version.is_empty(),
        "case {case:?}: CreateLaunchTemplateVersion must report the version's number, got {body}"
    );
    version
}
