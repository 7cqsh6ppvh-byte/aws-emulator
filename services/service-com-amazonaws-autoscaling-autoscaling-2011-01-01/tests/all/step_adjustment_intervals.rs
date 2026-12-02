// SPDX-License-Identifier: CC0-1.0

//! The intervals a step scaling policy's `StepAdjustments` may describe — driven end to end
//! over the wire this service speaks (`awsQuery`).
//!
//! RULE: "the ranges of your step adjustments can't overlap" (`StepAdjustment`), because a
//! step policy answers ONE adjustment for a breach: a put whose steps describe two intervals
//! that share a metric value is refused HTTP 400 `ValidationError` with the service's own
//! fixed sentence, nothing is stored, and the group's policy read reports no such policy —
//! while a put whose intervals are disjoint is served and read back with the steps it stated.
//!
//! An interval is the pair of offsets from the alarm's breach threshold the step lies
//! between, its lower bound included and its upper excluded ("if the metric value is above
//! the breach threshold, the lower bound is inclusive",
//! `StepAdjustment$MetricIntervalLowerBound`), and a bound the request leaves out is
//! unbounded on that side.
//!
//! The rows differ along what the rule generalises over: HOW the intervals meet (a shared
//! stretch, one nested inside another, two identical steps, two unbounded on the same side),
//! WHERE on the metric line they sit (above the threshold, below it, across it), HOW MANY
//! steps the policy carries, and which disjoint arrangements are served (adjacent steps, a
//! single unbounded step, a partition of the whole line).

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{borrowed, emulator, p, query, tag_value, tag_values, xml_unescape};

/// The launch template every group here launches from, seeded by the harness.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// The code Amazon EC2 Auto Scaling answers a request whose values it cannot use.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence AWS refuses overlapping steps with, written out here rather than imported, so
/// a wrong constant in the implementation cannot make this suite pass.
const INTERVALS_CANNOT_OVERLAP: &str = "StepAdjustment intervals cannot overlap.";

/// One step of a policy: its bounds, each `None` where the request states none, and the
/// adjustment it applies.
struct Step {
    lower: Option<&'static str>,
    upper: Option<&'static str>,
    adjustment: &'static str,
}

/// One row: the case, the steps one put states, and whether the put must be refused.
struct Row {
    case: &'static str,
    steps: &'static [Step],
    overlapping: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "one step unbounded above",
        steps: &[Step {
            lower: Some("0"),
            upper: None,
            adjustment: "1",
        }],
        overlapping: false,
    },
    Row {
        case: "two adjacent steps above the threshold",
        steps: &[
            Step {
                lower: Some("0"),
                upper: Some("30"),
                adjustment: "1",
            },
            Step {
                lower: Some("30"),
                upper: None,
                adjustment: "3",
            },
        ],
        overlapping: false,
    },
    Row {
        case: "a partition of the whole metric line",
        steps: &[
            Step {
                lower: None,
                upper: Some("-10"),
                adjustment: "-2",
            },
            Step {
                lower: Some("-10"),
                upper: Some("0"),
                adjustment: "-1",
            },
            Step {
                lower: Some("0"),
                upper: None,
                adjustment: "2",
            },
        ],
        overlapping: false,
    },
    Row {
        case: "two steps sharing a stretch above the threshold",
        steps: &[
            Step {
                lower: Some("0"),
                upper: Some("30"),
                adjustment: "1",
            },
            Step {
                lower: Some("15"),
                upper: None,
                adjustment: "3",
            },
        ],
        overlapping: true,
    },
    Row {
        case: "one step nested inside another",
        steps: &[
            Step {
                lower: Some("0"),
                upper: Some("50"),
                adjustment: "1",
            },
            Step {
                lower: Some("10"),
                upper: Some("20"),
                adjustment: "2",
            },
        ],
        overlapping: true,
    },
    Row {
        case: "the same interval stated twice",
        steps: &[
            Step {
                lower: Some("0"),
                upper: Some("10"),
                adjustment: "1",
            },
            Step {
                lower: Some("0"),
                upper: Some("10"),
                adjustment: "2",
            },
        ],
        overlapping: true,
    },
    Row {
        case: "two steps unbounded below",
        steps: &[
            Step {
                lower: None,
                upper: Some("-5"),
                adjustment: "-1",
            },
            Step {
                lower: None,
                upper: Some("-20"),
                adjustment: "-2",
            },
        ],
        overlapping: true,
    },
    Row {
        case: "two steps unbounded above",
        steps: &[
            Step {
                lower: Some("0"),
                upper: None,
                adjustment: "1",
            },
            Step {
                lower: Some("40"),
                upper: None,
                adjustment: "2",
            },
        ],
        overlapping: true,
    },
    Row {
        case: "two steps sharing a stretch below the threshold",
        steps: &[
            Step {
                lower: None,
                upper: Some("-5"),
                adjustment: "-1",
            },
            Step {
                lower: Some("-20"),
                upper: Some("0"),
                adjustment: "-2",
            },
        ],
        overlapping: true,
    },
    Row {
        case: "a third step overlapping two disjoint ones",
        steps: &[
            Step {
                lower: Some("0"),
                upper: Some("10"),
                adjustment: "1",
            },
            Step {
                lower: Some("10"),
                upper: Some("20"),
                adjustment: "2",
            },
            Step {
                lower: Some("5"),
                upper: Some("15"),
                adjustment: "3",
            },
        ],
        overlapping: true,
    },
];

/// The parameters one row's steps are stated as.
fn step_params(row: &Row) -> Vec<(String, String)> {
    let mut params = Vec::new();
    for (index, step) in row.steps.iter().enumerate() {
        let member = format!("StepAdjustments.member.{}", index + 1);
        if let Some(lower) = step.lower {
            params.push(p(&format!("{member}.MetricIntervalLowerBound"), lower));
        }
        if let Some(upper) = step.upper {
            params.push(p(&format!("{member}.MetricIntervalUpperBound"), upper));
        }
        params.push(p(&format!("{member}.ScalingAdjustment"), step.adjustment));
    }
    params
}

/// The `(code, message)` of a refusal, the message unescaped as it was worded.
fn refusal(body: &str) -> (String, String) {
    (
        tag_value(body, "Code"),
        xml_unescape(&tag_value(body, "Message")),
    )
}

/// Create the group every row's put addresses.
async fn create_group(router: &MultiServiceRouter, name: &str) {
    let (status, body) = query(
        router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", name),
            LAUNCH_SOURCE,
            ("MinSize", "0"),
            ("MaxSize", "4"),
            ("DesiredCapacity", "0"),
            ("AvailabilityZones.member.1", "us-west-2a"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the group {name:?} must be created, got {status}: {body}"
    );
}

/// The policy names the group's own policy read reports.
async fn described_policy_names(
    router: &MultiServiceRouter,
    group: &str,
    case: &str,
) -> Vec<String> {
    let (status, body) = query(router, "DescribePolicies", &[("AutoScalingGroupName", group)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePolicies must answer 200, got {status}: {body}"
    );
    tag_values(&body, "PolicyName")
}

#[tokio::test]
async fn a_step_policy_is_stored_only_where_its_intervals_are_disjoint() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        let group = "asg-step-intervals";
        create_group(&router, group).await;

        let policy = "stepped";
        let mut params = vec![
            p("AutoScalingGroupName", group),
            p("PolicyName", policy),
            p("PolicyType", "StepScaling"),
            p("AdjustmentType", "ChangeInCapacity"),
        ];
        params.extend(step_params(row));

        let (status, body) = query(&router, "PutScalingPolicy", &borrowed(&params)).await;
        if row.overlapping {
            assert_eq!(
                status, 400,
                "case {case:?}: a put whose step intervals overlap must be refused, got \
                 {status}: {body}"
            );
            let answered = refusal(&body);
            assert_eq!(
                (answered.0.as_str(), answered.1.as_str()),
                (VALIDATION_ERROR, INTERVALS_CANNOT_OVERLAP),
                "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
            );
            assert!(
                described_policy_names(&router, group, case).await.is_empty(),
                "case {case:?}: the refused put must leave the group no policy to read"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: a put whose step intervals are disjoint must be served, got \
             {status}: {body}"
        );
        assert_eq!(
            described_policy_names(&router, group, case).await,
            vec![policy.to_string()],
            "case {case:?}: the served put must leave the policy to read"
        );

        // And the policy reports the steps it was put with: one bound per step the request
        // stated, and the adjustment each selects.
        let (status, body) = query(
            &router,
            "DescribePolicies",
            &[
                ("AutoScalingGroupName", group),
                ("PolicyNames.member.1", policy),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the policy read must answer 200, got {status}: {body}"
        );
        let adjustments = tag_values(&body, "ScalingAdjustment");
        let expected: Vec<String> = row
            .steps
            .iter()
            .map(|step| step.adjustment.to_string())
            .collect();
        assert_eq!(
            adjustments, expected,
            "case {case:?}: the stored policy must report every step it was put with, got \
             {adjustments:?}"
        );
    }
}

/// RULE, read from the UPDATE side: a put that would replace a stored policy's steps with
/// overlapping ones is refused as well, and the policy keeps the steps it had.
#[tokio::test]
async fn a_refused_put_leaves_a_stored_policys_steps_alone() {
    let (router, _engine) = emulator();
    let group = "asg-step-intervals-update";
    create_group(&router, group).await;
    let policy = "stepped";

    let standing = vec![
        p("AutoScalingGroupName", group),
        p("PolicyName", policy),
        p("PolicyType", "StepScaling"),
        p("AdjustmentType", "ChangeInCapacity"),
        p("StepAdjustments.member.1.MetricIntervalLowerBound", "0"),
        p("StepAdjustments.member.1.ScalingAdjustment", "1"),
    ];
    let (status, body) = query(&router, "PutScalingPolicy", &borrowed(&standing)).await;
    assert_eq!(
        status, 200,
        "the policy the update replaces must be put, got {status}: {body}"
    );

    let overlapping = vec![
        p("AutoScalingGroupName", group),
        p("PolicyName", policy),
        p("PolicyType", "StepScaling"),
        p("AdjustmentType", "ChangeInCapacity"),
        p("StepAdjustments.member.1.MetricIntervalLowerBound", "0"),
        p("StepAdjustments.member.1.MetricIntervalUpperBound", "25"),
        p("StepAdjustments.member.1.ScalingAdjustment", "4"),
        p("StepAdjustments.member.2.MetricIntervalLowerBound", "12"),
        p("StepAdjustments.member.2.ScalingAdjustment", "5"),
    ];
    let (status, body) = query(&router, "PutScalingPolicy", &borrowed(&overlapping)).await;
    assert_eq!(
        status, 400,
        "a put whose step intervals overlap must be refused, got {status}: {body}"
    );

    let (status, body) = query(
        &router,
        "DescribePolicies",
        &[
            ("AutoScalingGroupName", group),
            ("PolicyNames.member.1", policy),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the policy read must answer 200, got {status}: {body}"
    );
    assert_eq!(
        tag_values(&body, "ScalingAdjustment"),
        vec!["1".to_string()],
        "the refused put must leave the stored policy's one step alone, got {body}"
    );
}
