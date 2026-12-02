// SPDX-License-Identifier: CC0-1.0

//! WHICH Auto Scaling groups may hold a warm pool — driven end to end over the wire this
//! service speaks (`awsQuery`), with Amazon EC2 on the same engine so the launch template the
//! groups launch from is the account's own.
//!
//! RULE: a warm pool holds instances the group starts, each one unit of On-Demand capacity it
//! contributes when it moves into service, so a group whose mixed instances policy buys Spot
//! capacity ("expressed as a number … if set to 100, only On-Demand Instances are used",
//! `InstancesDistribution$OnDemandPercentageAboveBaseCapacity`) or states its capacity in
//! weights ("the number of capacity units provided by each instance type",
//! `LaunchTemplateOverrides$WeightedCapacity`) can hold none: `PutWarmPool` on such a group is
//! refused HTTP 400 `ValidationError` with the service's own fixed sentence and the group
//! keeps no warm-pool configuration at all, while a group whose capacity is all On-Demand and
//! unweighted — with or without a mixed instances policy — is served and reads its pool back.
//!
//! The rows differ along what the rule generalises over: WHICH half of the policy excludes the
//! pool (the weight an override carries, the share of the capacity above the base that is not
//! On-Demand), the VALUE that states it (each published bound of the percentage and one
//! inside it, a weight on the first override and on a later one), whether the policy states
//! the other members at all, and whether the group has a mixed instances policy to begin with.

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, element_or_absent, emulator, p, query, tag_value,
    xml_unescape,
};

/// The launch template every group here launches from, created over Amazon EC2's own wire.
const TEMPLATE: &str = "lt-warm-pool-eligibility";

/// Two instance types Amazon EC2's own catalog publishes, for the policies whose overrides
/// name the types they launch.
const FIRST_TYPE: &str = "t3.micro";
const SECOND_TYPE: &str = "m5.large";

/// The code Amazon EC2 Auto Scaling answers a request whose values it cannot use.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence AWS refuses such a put with, written out here rather than imported, so a
/// wrong constant in the implementation cannot make this suite pass.
const WARM_POOL_NOT_SUPPORTED: &str =
    "You can't add a warm pool to an Auto Scaling group that requests Spot Instances or uses a \
     mixed instances policy with Spot allocation or instance weights. Warm pools support mixed \
     instances policies only when they are configured for On-Demand Instances without instance \
     weights.";

/// The wire prefixes a group's policy states its parts under.
const FIRST_OVERRIDE: &str = "MixedInstancesPolicy.LaunchTemplate.Overrides.member.1";
const SECOND_OVERRIDE: &str = "MixedInstancesPolicy.LaunchTemplate.Overrides.member.2";
const DISTRIBUTION: &str = "MixedInstancesPolicy.InstancesDistribution";

/// One row: the case, the launch source and policy members the group is created with, and
/// whether a warm pool may be put on it.
struct Row {
    case: &'static str,
    members: fn() -> Vec<(String, String)>,
    excluded: bool,
}

/// The launch template of a mixed instances policy, named the way a policy names it.
fn policy_template() -> Vec<(String, String)> {
    vec![p(
        "MixedInstancesPolicy.LaunchTemplate.LaunchTemplateSpecification.LaunchTemplateName",
        TEMPLATE,
    )]
}

fn override_type(prefix: &str, instance_type: &str) -> Vec<(String, String)> {
    vec![p(&format!("{prefix}.InstanceType"), instance_type)]
}

fn override_weight(prefix: &str, weight: &str) -> Vec<(String, String)> {
    vec![p(&format!("{prefix}.WeightedCapacity"), weight)]
}

fn distribution(member: &str, value: &str) -> Vec<(String, String)> {
    vec![p(&format!("{DISTRIBUTION}.{member}"), value)]
}

const ROWS: &[Row] = &[
    Row {
        case: "a group launching from a launch template alone",
        members: || vec![p("LaunchTemplate.LaunchTemplateName", TEMPLATE)],
        excluded: false,
    },
    Row {
        case: "a mixed instances policy whose overrides carry no weight",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                override_type(SECOND_OVERRIDE, SECOND_TYPE),
            ]
            .concat()
        },
        excluded: false,
    },
    Row {
        case: "a mixed instances policy whose capacity above the base is all On-Demand",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                distribution("OnDemandPercentageAboveBaseCapacity", "100"),
            ]
            .concat()
        },
        excluded: false,
    },
    Row {
        case: "an all-On-Demand policy that also names the Spot allocation strategy",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                distribution("OnDemandPercentageAboveBaseCapacity", "100"),
                distribution("SpotAllocationStrategy", "capacity-optimized"),
            ]
            .concat()
        },
        excluded: false,
    },
    Row {
        case: "a policy whose capacity above the base is all Spot",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                distribution("OnDemandPercentageAboveBaseCapacity", "0"),
            ]
            .concat()
        },
        excluded: true,
    },
    Row {
        case: "a policy that splits the capacity above the base",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                distribution("OnDemandPercentageAboveBaseCapacity", "60"),
            ]
            .concat()
        },
        excluded: true,
    },
    Row {
        case: "a policy one percentage short of all On-Demand",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                distribution("OnDemandPercentageAboveBaseCapacity", "99"),
            ]
            .concat()
        },
        excluded: true,
    },
    Row {
        case: "a policy weighting its first override",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                override_weight(FIRST_OVERRIDE, "2"),
            ]
            .concat()
        },
        excluded: true,
    },
    Row {
        case: "a policy weighting a later override",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                override_type(SECOND_OVERRIDE, SECOND_TYPE),
                override_weight(SECOND_OVERRIDE, "4"),
            ]
            .concat()
        },
        excluded: true,
    },
    Row {
        case: "a policy that is all On-Demand but weights its instances",
        members: || {
            [
                policy_template(),
                override_type(FIRST_OVERRIDE, FIRST_TYPE),
                override_weight(FIRST_OVERRIDE, "8"),
                distribution("OnDemandPercentageAboveBaseCapacity", "100"),
            ]
            .concat()
        },
        excluded: true,
    },
];

/// The `(code, message)` of a refusal, the message unescaped as it was worded.
fn refusal(body: &str) -> (String, String) {
    (
        tag_value(body, "Code"),
        xml_unescape(&tag_value(body, "Message")),
    )
}

/// Create the group of one row and assert the create succeeded.
async fn create_group(router: &MultiServiceRouter, name: &str, row: &Row) {
    let mut params = vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", "0"),
        p("AvailabilityZones.member.1", "us-west-2a"),
    ];
    params.extend((row.members)());
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {:?}: the group must be created, got {status}: {body}",
        row.case
    );
}

/// The warm pool the group's own read reports, as the body of its configuration element —
/// `None` where the group holds no pool at all.
async fn described_warm_pool(
    router: &MultiServiceRouter,
    group: &str,
    case: &str,
) -> Option<String> {
    let (status, body) = query(
        router,
        "DescribeWarmPool",
        &[("AutoScalingGroupName", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeWarmPool must answer 200, got {status}: {body}"
    );
    element_or_absent(&body, "WarmPoolConfiguration").map(str::to_string)
}

#[tokio::test]
async fn a_warm_pool_is_put_only_on_a_group_that_can_maintain_one() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        create_launch_template(&router, TEMPLATE).await;
        let group = "asg-warm-pool-eligibility";
        create_group(&router, group, row).await;

        let (status, body) = query(
            &router,
            "PutWarmPool",
            &[("AutoScalingGroupName", group), ("MinSize", "1")],
        )
        .await;
        if row.excluded {
            assert_eq!(
                status, 400,
                "case {case:?}: a warm pool on such a group must be refused, got {status}: {body}"
            );
            let answered = refusal(&body);
            assert_eq!(
                (answered.0.as_str(), answered.1.as_str()),
                (VALIDATION_ERROR, WARM_POOL_NOT_SUPPORTED),
                "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
            );
            assert_eq!(
                described_warm_pool(&router, group, case).await,
                None,
                "case {case:?}: the refused put must leave the group no warm pool"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: a warm pool on an all-On-Demand unweighted group must be served, \
             got {status}: {body}"
        );
        let reported = described_warm_pool(&router, group, case).await;
        let reported = reported.unwrap_or_else(|| {
            panic!("case {case:?}: the served put must leave a warm pool to read")
        });
        assert!(
            reported.contains("<MinSize>1</MinSize>"),
            "case {case:?}: the pool must report the size it was put with, got {reported:?}"
        );
    }
}

/// RULE, from the other side: a group that HOLDS a warm pool cannot be given such a policy
/// either, and the refused update leaves both the policy and the pool as they were.
#[tokio::test]
async fn an_update_cannot_give_a_pooled_group_a_policy_that_excludes_its_pool() {
    for row in ROWS.iter().filter(|row| row.excluded) {
        let case = row.case;
        let (router, _engine) = emulator();
        create_launch_template(&router, TEMPLATE).await;
        let group = "asg-warm-pool-eligibility-update";
        let (status, body) = query(
            &router,
            "CreateAutoScalingGroup",
            &[
                ("AutoScalingGroupName", group),
                ("LaunchTemplate.LaunchTemplateName", TEMPLATE),
                ("MinSize", "0"),
                ("MaxSize", "2"),
                ("DesiredCapacity", "0"),
                ("AvailabilityZones.member.1", "us-west-2a"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the pooled group must be created, got {status}: {body}"
        );
        let (status, body) = query(
            &router,
            "PutWarmPool",
            &[("AutoScalingGroupName", group), ("MinSize", "1")],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the warm pool of the unweighted group must be put, got {status}: \
             {body}"
        );

        let mut params = vec![p("AutoScalingGroupName", group)];
        params.extend((row.members)());
        let (status, body) = query(&router, "UpdateAutoScalingGroup", &borrowed(&params)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: giving a pooled group such a policy must be refused, got {status}: \
             {body}"
        );
        let answered = refusal(&body);
        assert_eq!(
            (answered.0.as_str(), answered.1.as_str()),
            (VALIDATION_ERROR, WARM_POOL_NOT_SUPPORTED),
            "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
        );
        assert!(
            described_warm_pool(&router, group, case).await.is_some(),
            "case {case:?}: the refused update must leave the group's warm pool in place"
        );
        let (status, body) = query(
            &router,
            "DescribeAutoScalingGroups",
            &[("AutoScalingGroupNames.member.1", group)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeAutoScalingGroups must answer 200, got {status}: {body}"
        );
        assert_eq!(
            element_or_absent(&body, "MixedInstancesPolicy"),
            None,
            "case {case:?}: the refused update must give the group no policy, got {body}"
        );
    }
}
