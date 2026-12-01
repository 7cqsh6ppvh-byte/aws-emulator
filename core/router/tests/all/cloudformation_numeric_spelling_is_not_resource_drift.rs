// SPDX-License-Identifier: CC0-1.0

//! What a drift check calls a DIFFERENT value: the number, never the spelling each side
//! renders it in.
//!
//! The RULE under test: **`DetectStackDrift` "compares the actual configuration of the
//! resource with its expected template configuration", so a declared property and the value
//! the owning service reports under the same name are one configuration value whenever they
//! denote the same NUMBER — a template's integer against the double the API member models, a
//! quoted template scalar, a text padded with zeroes or written with an exponent — and a
//! resource nothing has been changed in is `IN_SYNC`; only a value denoting a DIFFERENT
//! number, or a changed text, makes the resource `MODIFIED`, with one `PropertyDifference` at
//! that property's path.**
//!
//! Two crates have to agree for that to hold — CloudFormation holds the stack and runs the
//! comparison, Amazon CloudWatch holds the alarms and reports what they are now (its
//! `Threshold` member is modelled as a double, so an integer declaration comes back with a
//! fractional part) — so the suite lives here rather than in either of them.
//!
//! The rows differ along the two spellings one value is written in on the two sides, and
//! along the value itself (a whole number, a fraction, zero, a padded text, an exponent).
//! The second leg is the other half of the same rule: a number really changed out of band,
//! and a text really changed out of band, each reported as the one difference it is while
//! every other row stays `IN_SYNC`.
//!
//! Nothing here sleeps for a span the emulator owes: every wait polls for the CONDITION with
//! a deadline far longer than the spans these transitions take.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{block_of, element, elements, form_encode, members_of, physical_ids_of};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The API versions the two services' query requests carry.
const CFN_VERSION: &str = "2010-05-15";
const CLOUDWATCH_VERSION: &str = "2010-08-01";

/// CloudWatch's signing name, which its regional endpoint is addressed by.
const CLOUDWATCH: &str = "monitoring";

/// The stack under test.
const STACK: &str = "numeric-spelling-drift-stack";

/// The series every alarm of the stack watches: a namespace of the client's own, and the
/// metric a client alarms on.
const NAMESPACE: &str = "Custom/DriftSpelling";
const METRIC: &str = "Errors";

/// The description every alarm is declared with, and the one the out-of-band text change puts
/// on one of them.
const DECLARED_DESCRIPTION: &str = "declared by the template";
const CHANGED_DESCRIPTION: &str = "edited outside the stack";

/// How long a leg waits for a state the clock owes (the stack's own status moves, the
/// detection's completion) and how often it looks. Generous, and only here so a failure is a
/// failure rather than a hang: every wait below waits for its CONDITION, never for a time.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);

/// One row: an alarm of the stack, the `Threshold` and `Period` its declaration spells, and
/// the number each of them denotes.
struct Row {
    case: &'static str,
    logical_id: &'static str,
    /// The `Threshold` as the TEMPLATE spells it — a JSON token, so a row can declare a
    /// number, a number with a fractional part, or a quoted text.
    declared_threshold: &'static str,
    /// The number that declaration denotes, which is what CloudWatch must hold.
    threshold: f64,
    /// The `Period` as the template spells it, and the number it denotes.
    declared_period: &'static str,
    period: f64,
}

/// The rows: every spelling a declaration gives a number that the owning service's own model
/// renders differently.
const ROWS: &[Row] = &[
    Row {
        case: "an integer declaration of a member modelled as a double",
        logical_id: "IntegerThreshold",
        declared_threshold: "1",
        threshold: 1.0,
        declared_period: "60",
        period: 60.0,
    },
    Row {
        case: "a whole number the template wrote with a fractional part",
        logical_id: "TrailingZeroThreshold",
        declared_threshold: "2.0",
        threshold: 2.0,
        declared_period: "120",
        period: 120.0,
    },
    Row {
        case: "a number the template quoted",
        logical_id: "QuotedThreshold",
        declared_threshold: "\"3\"",
        threshold: 3.0,
        declared_period: "\"60\"",
        period: 60.0,
    },
    Row {
        case: "a quoted number padded with zeroes",
        logical_id: "PaddedThreshold",
        declared_threshold: "\"007\"",
        threshold: 7.0,
        declared_period: "300",
        period: 300.0,
    },
    Row {
        case: "a quoted number written with an exponent",
        logical_id: "ExponentThreshold",
        declared_threshold: "\"1e3\"",
        threshold: 1000.0,
        declared_period: "60",
        period: 60.0,
    },
    Row {
        case: "a fractional number",
        logical_id: "FractionalThreshold",
        declared_threshold: "15000.5",
        threshold: 15_000.5,
        declared_period: "60",
        period: 60.0,
    },
    Row {
        case: "zero",
        logical_id: "ZeroThreshold",
        declared_threshold: "0",
        threshold: 0.0,
        declared_period: "60",
        period: 60.0,
    },
];

/// The row whose alarm the second leg changes the THRESHOLD of, out of band, and the number it
/// is changed to — a different number, so it is drift.
const NUMBER_CHANGED_ROW: &str = "IntegerThreshold";
const CHANGED_THRESHOLD: f64 = 5.0;

/// The row whose alarm the second leg changes the DESCRIPTION of, out of band.
const TEXT_CHANGED_ROW: &str = "QuotedThreshold";

/// The whole emulator over one engine, exactly as the binary assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// Call one query operation of `service`, answered with its status and XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One CloudFormation operation that must succeed.
async fn cfn(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "cloudformation", CFN_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "CloudFormation {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One CloudWatch operation that must succeed.
async fn cloudwatch(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, CLOUDWATCH, CLOUDWATCH_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "CloudWatch {action} must succeed, got {status} with body {body}"
    );
    body
}

/// The template the stack declares: one alarm per row, each spelling its threshold and its
/// period the way that row does.
fn template() -> String {
    let resources: Vec<String> = ROWS
        .iter()
        .map(|row| {
            format!(
                r#""{logical}":{{"Type":"AWS::CloudWatch::Alarm","Properties":{{
                   "AlarmDescription":"{DECLARED_DESCRIPTION}",
                   "Namespace":"{NAMESPACE}","MetricName":"{METRIC}",
                   "ComparisonOperator":"GreaterThanThreshold","EvaluationPeriods":1,
                   "Statistic":"Sum","TreatMissingData":"notBreaching",
                   "ActionsEnabled":true,
                   "Threshold":{threshold},"Period":{period}}}}}"#,
                logical = row.logical_id,
                threshold = row.declared_threshold,
                period = row.declared_period,
            )
        })
        .collect();
    format!("{{\"Resources\":{{{}}}}}", resources.join(","))
}

/// Whether a stack status is one the stack settles at, rather than one it passes through.
fn settled(status: &str) -> bool {
    status.ends_with("_COMPLETE") || status.ends_with("_FAILED")
}

/// Poll `DescribeStacks` until the stack settles, and answer the answer it settled in.
async fn settle(router: &MultiServiceRouter) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = cfn(router, "DescribeStacks", &[("StackName", STACK)]).await;
        let status = element(&body, "StackStatus");
        if settled(&status) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "the stack never left {status:?}: last answer {body}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The stack's FAILED resource events, each as `logical id: status: reason` — what an
/// operation that did not complete has to say for itself.
async fn failed_events(router: &MultiServiceRouter) -> Vec<String> {
    let body = cfn(router, "DescribeStackEvents", &[("StackName", STACK)]).await;
    members_of(&body)
        .into_iter()
        .filter_map(|event| {
            let status = elements(event, "ResourceStatus").into_iter().next()?;
            if !status.contains("FAILED") {
                return None;
            }
            let logical_id = elements(event, "LogicalResourceId").into_iter().next()?;
            let reason = elements(event, "ResourceStatusReason")
                .into_iter()
                .next()
                .unwrap_or_default();
            Some(format!("{logical_id}: {status}: {reason}"))
        })
        .collect()
}

/// Detect the stack's drift and poll until the detection is no longer in progress, answering
/// `(DetectionStatus, StackDriftStatus, DriftedStackResourceCount)`.
async fn detect_drift(router: &MultiServiceRouter, case: &str) -> (String, String, String) {
    let body = cfn(router, "DetectStackDrift", &[("StackName", STACK)]).await;
    let detection_id = element(&body, "StackDriftDetectionId");
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = cfn(
            router,
            "DescribeStackDriftDetectionStatus",
            &[("StackDriftDetectionId", detection_id.as_str())],
        )
        .await;
        let detection_status = element(&body, "DetectionStatus");
        if detection_status != "DETECTION_IN_PROGRESS" {
            return (
                detection_status,
                element(&body, "StackDriftStatus"),
                element(&body, "DriftedStackResourceCount"),
            );
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the detection never left {detection_status:?}: last answer {body}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// One property difference as a drift record reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Difference {
    path: String,
    expected: String,
    actual: String,
    kind: String,
}

/// One resource's drift as `DescribeStackResourceDrifts` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedDrift {
    status: String,
    differences: Vec<Difference>,
}

/// Every drift record the stack holds, keyed by logical id.
async fn resource_drifts(router: &MultiServiceRouter) -> BTreeMap<String, ReportedDrift> {
    let body = cfn(
        router,
        "DescribeStackResourceDrifts",
        &[("StackName", STACK)],
    )
    .await;
    // One record per `<StackId>`, which is each `StackResourceDrift`'s first member and
    // appears once in each: the records carry nested `<member>` lists of their own (their
    // property differences), so splitting on `<member` would cut a record in half. Each
    // record's own members are then read inside it.
    let drifts = block_of(&body, "StackResourceDrifts").unwrap_or_default();
    drifts
        .split("<StackId>")
        .skip(1)
        .filter_map(|record| {
            let logical_id = elements(record, "LogicalResourceId").into_iter().next()?;
            let status = elements(record, "StackResourceDriftStatus")
                .into_iter()
                .next()?;
            let differences = members_of(record)
                .into_iter()
                .filter_map(|difference| {
                    Some(Difference {
                        path: elements(difference, "PropertyPath").into_iter().next()?,
                        expected: elements(difference, "ExpectedValue").into_iter().next()?,
                        actual: elements(difference, "ActualValue").into_iter().next()?,
                        kind: elements(difference, "DifferenceType").into_iter().next()?,
                    })
                })
                .collect();
            Some((
                logical_id,
                ReportedDrift {
                    status,
                    differences,
                },
            ))
        })
        .collect()
}

/// The number `text` denotes, for an assertion about a VALUE rather than about a spelling.
fn denoted(text: &str) -> Option<f64> {
    text.parse::<f64>().ok()
}

/// Put one alarm's whole configuration through CloudWatch's own API — the way a client changes
/// an alarm out of band: "the update completely overwrites the previous configuration of the
/// alarm", so every member the template declared is sent beside the one being changed.
async fn put_alarm(
    router: &MultiServiceRouter,
    name: &str,
    description: &str,
    threshold: f64,
    period: &str,
) {
    cloudwatch(
        router,
        "PutMetricAlarm",
        &[
            ("AlarmName", name),
            ("AlarmDescription", description),
            ("Namespace", NAMESPACE),
            ("MetricName", METRIC),
            ("ComparisonOperator", "GreaterThanThreshold"),
            ("EvaluationPeriods", "1"),
            ("Statistic", "Sum"),
            ("TreatMissingData", "notBreaching"),
            ("ActionsEnabled", "true"),
            ("Threshold", &threshold.to_string()),
            ("Period", period),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_declared_numbers_spelling_is_not_drift_but_a_different_number_is() {
    let router = router();

    cfn(
        &router,
        "CreateStack",
        &[("StackName", STACK), ("TemplateBody", template().as_str())],
    )
    .await;
    let settled_body = settle(&router).await;
    let status = element(&settled_body, "StackStatus");
    // The failure events are read for the message's sake: a create that did not complete says
    // which resource refused and why.
    let failures = failed_events(&router).await;
    assert_eq!(
        status, "CREATE_COMPLETE",
        "expected the stack to complete, got {status:?} with the failures {failures:?}"
    );

    // Every alarm really exists in CloudWatch, holding the NUMBER its declaration denoted —
    // read where the alarm lives, so the comparison below is against real state.
    let created = physical_ids_of(&cfn(&router, "DescribeStackResources", &[("StackName", STACK)]).await);
    for row in ROWS {
        let name = created.get(row.logical_id).cloned().unwrap_or_default();
        assert!(
            !name.is_empty(),
            "case {:?}: expected the stack to report a physical id for {}, got {created:?}",
            row.case,
            row.logical_id
        );
        let described = cloudwatch(
            &router,
            "DescribeAlarms",
            &[("AlarmNames.member.1", name.as_str())],
        )
        .await;
        for (member, declared) in [("Threshold", row.threshold), ("Period", row.period)] {
            let reported = elements(&described, member).into_iter().next();
            let held = reported.as_deref().and_then(denoted);
            assert_eq!(
                held,
                Some(declared),
                "case {:?}: expected CloudWatch to hold {member} {declared} for {name:?}, got \
                 {reported:?} in {described}",
                row.case
            );
        }
    }

    // LEG 1: nothing has been changed, so nothing differs — whichever spelling each side
    // renders a declared number in.
    let (detection_status, drift_status, drifted_count) = detect_drift(&router, "the fresh stack").await;
    let reported = resource_drifts(&router).await;
    assert_eq!(
        detection_status, "DETECTION_COMPLETE",
        "case \"the fresh stack\": expected the detection to complete, got \
         {detection_status:?} with the records {reported:?}"
    );
    for row in ROWS {
        let record = reported.get(row.logical_id);
        assert_eq!(
            record,
            Some(&ReportedDrift {
                status: "IN_SYNC".to_string(),
                differences: Vec::new(),
            }),
            "case {:?}: expected {} to be IN_SYNC with no difference, got {record:?}",
            row.case,
            row.logical_id
        );
    }
    assert_eq!(
        (drift_status.as_str(), drifted_count.as_str()),
        ("IN_SYNC", "0"),
        "case \"the fresh stack\": expected a stack nothing has changed to be IN_SYNC with no \
         drifted resource, got the records {reported:?}"
    );

    // LEG 2: the other half of the same rule — a value really changed out of band is the one
    // difference the stack reports, and every other resource stays IN_SYNC.
    let number_changed = created
        .get(NUMBER_CHANGED_ROW)
        .cloned()
        .unwrap_or_default();
    put_alarm(
        &router,
        &number_changed,
        DECLARED_DESCRIPTION,
        CHANGED_THRESHOLD,
        "60",
    )
    .await;
    let text_changed = created.get(TEXT_CHANGED_ROW).cloned().unwrap_or_default();
    put_alarm(&router, &text_changed, CHANGED_DESCRIPTION, 3.0, "60").await;

    let (detection_status, drift_status, drifted_count) =
        detect_drift(&router, "after the out-of-band changes").await;
    let reported = resource_drifts(&router).await;
    assert_eq!(
        (
            detection_status.as_str(),
            drift_status.as_str(),
            drifted_count.as_str()
        ),
        ("DETECTION_COMPLETE", "DRIFTED", "2"),
        "case \"after the out-of-band changes\": expected the stack to carry exactly the two \
         changes, got the records {reported:?}"
    );
    for row in ROWS {
        let record = reported.get(row.logical_id);
        if row.logical_id == NUMBER_CHANGED_ROW {
            // The changed NUMBER, reported at its own path: the difference carries the value
            // each side holds, so it is asserted as the numbers they denote rather than as
            // either side's spelling of them.
            let difference = record
                .map(|record| record.differences.as_slice())
                .unwrap_or_default();
            assert_eq!(
                (
                    record.map(|record| record.status.as_str()),
                    difference.len()
                ),
                (Some("MODIFIED"), 1),
                "case {:?}: expected one difference on {}, got {record:?}",
                row.case,
                row.logical_id
            );
            let difference = difference.first().expect("the one difference");
            assert_eq!(
                (
                    difference.path.as_str(),
                    difference.kind.as_str(),
                    denoted(&difference.expected),
                    denoted(&difference.actual),
                ),
                (
                    "/Threshold",
                    "NOT_EQUAL",
                    Some(row.threshold),
                    Some(CHANGED_THRESHOLD),
                ),
                "case {:?}: expected the changed threshold at /Threshold, got {difference:?}",
                row.case
            );
        } else if row.logical_id == TEXT_CHANGED_ROW {
            assert_eq!(
                record,
                Some(&ReportedDrift {
                    status: "MODIFIED".to_string(),
                    differences: vec![Difference {
                        path: "/AlarmDescription".to_string(),
                        expected: DECLARED_DESCRIPTION.to_string(),
                        actual: CHANGED_DESCRIPTION.to_string(),
                        kind: "NOT_EQUAL".to_string(),
                    }],
                }),
                "case {:?}: expected the changed description as the one difference on {}, got \
                 {record:?}",
                row.case,
                row.logical_id
            );
        } else {
            assert_eq!(
                record,
                Some(&ReportedDrift {
                    status: "IN_SYNC".to_string(),
                    differences: Vec::new(),
                }),
                "case {:?}: expected {} to be untouched by the other alarms' changes, got \
                 {record:?}",
                row.case,
                row.logical_id
            );
        }
    }
}
