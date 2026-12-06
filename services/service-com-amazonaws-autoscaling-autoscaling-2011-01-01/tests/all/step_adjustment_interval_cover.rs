// SPDX-License-Identifier: CC0-1.0

//! What a step scaling policy's `StepAdjustments` have to COVER — driven end to end over the
//! wire this service speaks (`awsQuery`).
//!
//! RULE: the steps of one step-scaling policy describe ONE run of the metric line, each step
//! naming an interval of it — "the ranges of your step adjustments can't overlap or have a
//! gap" and "the upper and lower bound can't be null in the same step adjustment"
//! (`StepAdjustment`) — so a put whose steps leave a stretch between two of their intervals
//! uncovered, or whose step states neither bound, is refused HTTP 400 `ValidationError` with
//! the service's own fixed sentence for that defect, nothing is stored, and the group's policy
//! read reports no such policy; a put whose intervals meet is served and read back with the
//! steps it stated.
//!
//! (The overlapping half of the same sentence is this suite's sibling,
//! [`crate::step_adjustment_intervals`].)
//!
//! An interval is the pair of offsets from the alarm's breach threshold the step lies between,
//! its lower bound included and its upper excluded ("if the metric value is above the breach
//! threshold, the lower bound is inclusive",
//! `StepAdjustment$MetricIntervalLowerBound`), and a bound the request leaves out is unbounded
//! on that side.
//!
//! The rows differ along what the rule generalises over: WHICH defect the set carries (an
//! uncovered stretch, a step naming no interval at all), WHERE on the metric line it sits
//! (above the threshold, below it, across it), HOW WIDE the uncovered stretch is (whole and
//! fractional), HOW MANY steps the policy carries and which of them carries the defect, and
//! which arrangements are served (two adjacent steps, one unbounded step, a partition of the
//! whole line, steps meeting at a fractional bound).

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{borrowed, emulator, p, query, tag_value, tag_values, xml_unescape};

/// The launch template every group here launches from, seeded by the harness.
const LAUNCH_SOURCE: (&str, &str) = ("LaunchTemplate.LaunchTemplateName", "lt-1");

/// The code Amazon EC2 Auto Scaling answers a request whose values it cannot use.
const VALIDATION_ERROR: &str = "ValidationError";

/// The sentence AWS refuses a set of steps that leaves a stretch between two of its intervals
/// uncovered with, written out here rather than imported, so a wrong constant in the
/// implementation cannot make this suite pass.
const INTERVALS_CANNOT_HAVE_GAPS: &str = "StepAdjustment intervals cannot have gaps between them.";

/// The sentence AWS refuses a step that states neither of its bounds with, written out here
/// for the same reason.
const BOTH_BOUNDS_UNSPECIFIED: &str =
    "Both lower and upper bounds of a StepAdjustment cannot be left unspecified.";

/// One step of a policy: its bounds, each `None` where the request states none, and the
/// adjustment it applies.
struct Step {
    lower: Option<&'static str>,
    upper: Option<&'static str>,
    adjustment: &'static str,
}

/// One row: the case, the steps one put states, and the sentence the put must be refused with
/// — `None` where the set is one the service serves.
struct Row {
    case: &'static str,
    steps: &'static [Step],
    refused_with: Option<&'static str>,
}

/// A step stating both of its bounds.
const fn bounded(lower: &'static str, upper: &'static str, adjustment: &'static str) -> Step {
    Step {
        lower: Some(lower),
        upper: Some(upper),
        adjustment,
    }
}

/// A step unbounded ABOVE: it reaches every value at or past its lower bound.
const fn from(lower: &'static str, adjustment: &'static str) -> Step {
    Step {
        lower: Some(lower),
        upper: None,
        adjustment,
    }
}

/// A step unbounded BELOW: it reaches every value under its upper bound.
const fn upto(upper: &'static str, adjustment: &'static str) -> Step {
    Step {
        lower: None,
        upper: Some(upper),
        adjustment,
    }
}

/// A step stating NEITHER bound, which names no interval of the metric line.
const fn unbounded(adjustment: &'static str) -> Step {
    Step {
        lower: None,
        upper: None,
        adjustment,
    }
}

const ROWS: &[Row] = &[
    Row {
        case: "two steps with an uncovered stretch above the threshold",
        steps: &[bounded("0", "10", "1"), from("20", "3")],
        refused_with: Some(INTERVALS_CANNOT_HAVE_GAPS),
    },
    Row {
        case: "two steps with an uncovered stretch below the threshold",
        steps: &[upto("-20", "-3"), bounded("-10", "0", "-1")],
        refused_with: Some(INTERVALS_CANNOT_HAVE_GAPS),
    },
    Row {
        case: "an uncovered stretch across the threshold",
        steps: &[upto("-5", "-1"), from("5", "1")],
        refused_with: Some(INTERVALS_CANNOT_HAVE_GAPS),
    },
    Row {
        case: "three steps with the stretch between the last two uncovered",
        steps: &[upto("0", "-1"), bounded("0", "10", "1"), from("20", "3")],
        refused_with: Some(INTERVALS_CANNOT_HAVE_GAPS),
    },
    Row {
        case: "an uncovered stretch a fraction of the metric wide",
        steps: &[bounded("0", "2.5", "1"), from("3.5", "2")],
        refused_with: Some(INTERVALS_CANNOT_HAVE_GAPS),
    },
    Row {
        case: "steps stated out of order with an uncovered stretch between them",
        steps: &[from("30", "3"), bounded("0", "10", "1")],
        refused_with: Some(INTERVALS_CANNOT_HAVE_GAPS),
    },
    Row {
        case: "one step stating neither bound",
        steps: &[unbounded("1")],
        refused_with: Some(BOTH_BOUNDS_UNSPECIFIED),
    },
    Row {
        case: "a step stating neither bound beside a bounded one",
        steps: &[bounded("0", "10", "1"), unbounded("3")],
        refused_with: Some(BOTH_BOUNDS_UNSPECIFIED),
    },
    Row {
        case: "a step stating neither bound stated first",
        steps: &[unbounded("3"), from("10", "1")],
        refused_with: Some(BOTH_BOUNDS_UNSPECIFIED),
    },
    Row {
        case: "two adjacent steps above the threshold",
        steps: &[bounded("0", "10", "1"), from("10", "3")],
        refused_with: None,
    },
    Row {
        case: "one step unbounded above",
        steps: &[from("0", "1")],
        refused_with: None,
    },
    Row {
        case: "one step unbounded below",
        steps: &[upto("0", "-1")],
        refused_with: None,
    },
    Row {
        case: "a run partitioning the whole metric line",
        steps: &[upto("-10", "-2"), bounded("-10", "0", "-1"), from("0", "2")],
        refused_with: None,
    },
    Row {
        case: "adjacent steps meeting at a fractional bound",
        steps: &[bounded("0", "2.5", "1"), from("2.5", "2")],
        refused_with: None,
    },
];

/// The parameters one row's steps are stated as.
fn step_params(steps: &[Step]) -> Vec<(String, String)> {
    let mut params = Vec::new();
    for (index, step) in steps.iter().enumerate() {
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

/// One step-scaling put of `policy` onto `group`, carrying `steps`.
async fn put_steps(
    router: &MultiServiceRouter,
    group: &str,
    policy: &str,
    steps: &[Step],
) -> (u16, String) {
    let mut params = vec![
        p("AutoScalingGroupName", group),
        p("PolicyName", policy),
        p("PolicyType", "StepScaling"),
        p("AdjustmentType", "ChangeInCapacity"),
    ];
    params.extend(step_params(steps));
    query(router, "PutScalingPolicy", &borrowed(&params)).await
}

#[tokio::test]
async fn a_step_policy_is_stored_only_where_its_intervals_cover_one_run_of_the_metric_line() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = emulator();
        let group = "asg-step-cover";
        create_group(&router, group).await;

        let policy = "stepped";
        let (status, body) = put_steps(&router, group, policy, row.steps).await;

        if let Some(expected) = row.refused_with {
            assert_eq!(
                status, 400,
                "case {case:?}: a put whose steps do not describe one run of the metric line \
                 must be refused, got {status}: {body}"
            );
            let answered = refusal(&body);
            assert_eq!(
                (answered.0.as_str(), answered.1.as_str()),
                (VALIDATION_ERROR, expected),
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
            "case {case:?}: a put whose steps meet must be served, got {status}: {body}"
        );
        assert_eq!(
            described_policy_names(&router, group, case).await,
            vec![policy.to_string()],
            "case {case:?}: the served put must leave the policy to read"
        );

        // And the policy reports the steps it was put with, so the served set is the set the
        // request stated rather than one the service recomputed.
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

/// RULE, read from the UPDATE side: a put that would replace a stored policy's steps with a
/// set that does not cover one run of the metric line is refused as well, and the policy keeps
/// the steps it had.
#[tokio::test]
async fn a_refused_put_leaves_a_stored_policys_steps_alone() {
    let (router, _engine) = emulator();
    let group = "asg-step-cover-update";
    create_group(&router, group).await;
    let policy = "stepped";

    let standing = [bounded("0", "10", "1"), from("10", "3")];
    let (status, body) = put_steps(&router, group, policy, &standing).await;
    assert_eq!(
        status, 200,
        "the policy the update replaces must be put, got {status}: {body}"
    );

    for (case, steps, expected) in [
        (
            "a replacement leaving a stretch uncovered",
            &[bounded("0", "10", "4"), from("40", "5")][..],
            INTERVALS_CANNOT_HAVE_GAPS,
        ),
        (
            "a replacement stating a step with neither bound",
            &[unbounded("9")][..],
            BOTH_BOUNDS_UNSPECIFIED,
        ),
    ] {
        let (status, body) = put_steps(&router, group, policy, steps).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the replacement must be refused, got {status}: {body}"
        );
        let answered = refusal(&body);
        assert_eq!(
            (answered.0.as_str(), answered.1.as_str()),
            (VALIDATION_ERROR, expected),
            "case {case:?}: expected this rule's refusal, got {answered:?} with {body}"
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
            "case {case:?}: the policy read must answer 200, got {status}: {body}"
        );
        assert_eq!(
            tag_values(&body, "ScalingAdjustment"),
            vec!["1".to_string(), "3".to_string()],
            "case {case:?}: the refused put must leave the stored policy's steps alone, got \
             {body}"
        );
    }
}
