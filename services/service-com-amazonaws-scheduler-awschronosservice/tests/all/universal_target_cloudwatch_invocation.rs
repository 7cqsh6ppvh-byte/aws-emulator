// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target naming an operation of Amazon CloudWatch is INVOKED: end to end over
//! the wire through the real `MultiServiceRouter`, with CloudWatch, Amazon SQS and IAM
//! mounted beside EventBridge Scheduler on ONE engine — so the occurrence is asserted where
//! a client observes it, in the series CloudWatch holds afterwards and in the message the
//! schedule's dead-letter queue holds.
//!
//! RULE: a universal target names the CALL itself
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`), and at each occurrence
//! EventBridge Scheduler makes that call under `Target.RoleArn` with `Target.Input` as the
//! operation's own request — for EVERY service this emulator states the wire facts of, not
//! only the ones a templated target reaches. So a request the invoked operation ACCEPTS
//! leaves that operation's own effect in the called service and dead-letters nothing, while
//! one it REFUSES is a failed invocation: the occurrence is delivered to the queue
//! `Target.DeadLetterConfig.Arn` names, carrying the request the attempt made as its body
//! and the refusal the called service answered beside it, and the called service holds no
//! effect of the call at all.
//!
//! RULE: the `ERROR_CODE` a report carries is the code the INVOKED service's own client
//! names the refusal's class by — for a service whose model is query-compatible (which
//! CloudWatch's is) the LEGACY query code its errors carry beside their shape
//! (`smithy_query(query="operation",operation="PutMetricData")`: the
//! `InvalidParameterCombinationException` shape's `awsQueryError` code is
//! `InvalidParameterCombination`, and `MissingRequiredParameterException`'s is
//! `MissingParameter`) — and the `ERROR_MESSAGE` is the sentence that service worded, with
//! the member path taken from the position the offending member arrived at in the request.
//! Beside them the report names the retry bound the occurrence spent: every schedule below
//! admits no retry, so that allowance is spent by its one attempt.
//!
//! The rows span the class rather than one recorded case: they differ along whether
//! CloudWatch accepts the publish, along the FORM the accepted datum states its
//! observations in (one value, a statistic set, an array of values with their counts),
//! along the refusal's class (two different legacy codes), along WHICH members state the
//! same thing twice, and along the POSITION in the batch the refused datum arrived at —
//! which is what the reported member path is read from.
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{body_document, messages_once, received};
use crate::invocation_metrics::{emulator_with_cloudwatch, sum_in};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, given_queue, scheduler, seconds_from_now,
    POLL_INTERVAL, REGION,
};
use crate::wire_harness::account_id;

/// How long a wait watches for the condition it expects. Every schedule below states its
/// one occurrence [`OCCURRENCE_IN`] seconds ahead, so this is room for the clock's tick,
/// the call and the dead-letter delivery rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long a check of an ABSENCE keeps looking, so a delivery this emulator would have
/// made has had its chance. Nothing is asserted about how long anything took.
const QUIET_WINDOW: Duration = Duration::from_secs(10);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The IAM action the delivery of a dead-letter message is authorized by — the
/// `sqs:SendMessage` AWS documents for a schedule's dead-letter queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The IAM action a publish of metric data is subject to, which every row's execution role
/// holds ("Actions defined by Amazon CloudWatch", IAM Service Authorization Reference: this
/// service publishes its permissions under the `cloudwatch` prefix rather than under the
/// `monitoring` namespace its ARNs carry).
const PUT_METRIC_DATA: &str = "cloudwatch:PutMetricData";

/// The universal target every row names: CloudWatch's metric publish, named by that
/// service's SDK service id and the SDK's own name for the operation.
const TARGET: &str = "arn:aws:scheduler:::aws-sdk:cloudwatch:putMetricData";

/// The metric every row publishes into its own namespace.
const METRIC_NAME: &str = "ScheduledPut";

/// The dimension every datum below carries, so each row's series is read by the one reader
/// this test crate keeps for a published series.
const DIMENSION: &str = "Schedule";

/// The unit every datum below states (`MetricDatum$Unit`, enum value `Count`).
const UNIT: &str = "Count";

/// The legacy query codes CloudWatch's two refusals below carry beside their shapes
/// (`smithy_query(query="operation",operation="PutMetricData")`).
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";
/// See [`INVALID_PARAMETER_COMBINATION`].
const MISSING_PARAMETER: &str = "MissingParameter";

/// The `RetryPolicy` member a report names as the bound that ended the attempts, as that
/// shape spells it (`smithy_query(query="shape", shape="RetryPolicy")`): every schedule
/// below admits no retry, so its allowance is spent by the one attempt it makes.
const MAXIMUM_RETRY_ATTEMPTS: &str = "MaximumRetryAttempts";

/// What the row expects of its occurrence.
enum Expected {
    /// CloudWatch accepted the publish, and the series the request named holds this `Sum`.
    Landed(f64),
    /// CloudWatch refused the publish, under this error code and with this sentence.
    Refused {
        code: &'static str,
        message: String,
    },
}

/// One row: the metric data `Target.Input` publishes, and what the occurrence comes to.
struct Row {
    case: &'static str,
    /// The `MetricData` list the row's `Target.Input` carries, as a client wrote it.
    data: Value,
    expected: Expected,
}

/// The member path a refusal names the datum at the one-based `position` of the batch by,
/// as CloudWatch spells a list element (`MetricData.member.<n>`).
fn datum_path(position: usize) -> String {
    format!("MetricData.member.{position}")
}

/// How CloudWatch words a refusal of a datum stating the same thing two ways, over the two
/// member paths the request put them on.
fn mutually_exclusive(position: usize, first: &str, second: &str) -> String {
    let path = datum_path(position);
    format!(
        "The parameters {path}.{first} and {path}.{second} are mutually exclusive and you have \
         specified both."
    )
}

/// The table, built per run because each row's `Target.Input` is a document rather than
/// text: the rows differ along what the publish states and along what CloudWatch makes of
/// it.
fn rows() -> Vec<Row> {
    let dimensions = json!([{ "Name": DIMENSION, "Value": "fired" }]);
    let datum = |extra: Value| {
        let mut datum = json!({
            "MetricName": METRIC_NAME,
            "Dimensions": dimensions.clone(),
            "Unit": UNIT,
        });
        for (member, value) in extra.as_object().into_iter().flatten() {
            datum[member.as_str()] = value.clone();
        }
        datum
    };
    vec![
        Row {
            case: "a datum stating one value",
            data: json!([datum(json!({ "Value": 1.0 }))]),
            expected: Expected::Landed(1.0),
        },
        Row {
            case: "a datum stating a statistic set",
            data: json!([datum(json!({
                "StatisticValues": {
                    "SampleCount": 4.0,
                    "Sum": 10.0,
                    "Minimum": 1.0,
                    "Maximum": 4.0,
                },
            }))]),
            expected: Expected::Landed(10.0),
        },
        Row {
            case: "a datum stating an array of values with their counts",
            data: json!([datum(json!({
                "Values": [2.0, 3.0],
                "Counts": [1.0, 2.0],
            }))]),
            // Each value is weighted by the number of times it occurred: 2 once and 3
            // twice.
            expected: Expected::Landed(8.0),
        },
        Row {
            case: "a datum stating both a value and a statistic set",
            data: json!([datum(json!({
                "Value": 1.0,
                "StatisticValues": {
                    "SampleCount": 1.0,
                    "Sum": 1.0,
                    "Minimum": 1.0,
                    "Maximum": 1.0,
                },
            }))]),
            expected: Expected::Refused {
                code: INVALID_PARAMETER_COMBINATION,
                message: mutually_exclusive(1, "Value", "StatisticValues"),
            },
        },
        Row {
            case: "a second datum stating both a value and an array of values",
            data: json!([
                datum(json!({ "Value": 1.0 })),
                datum(json!({ "Value": 2.0, "Values": [2.0] })),
            ]),
            // The member path is read off the POSITION the offending datum arrived at, and
            // the whole batch is refused: the well-formed datum beside it lands nothing.
            expected: Expected::Refused {
                code: INVALID_PARAMETER_COMBINATION,
                message: mutually_exclusive(2, "Value", "Values"),
            },
        },
        Row {
            case: "a datum counting values it states none of",
            data: json!([datum(json!({ "Counts": [1.0] }))]),
            expected: Expected::Refused {
                code: INVALID_PARAMETER_COMBINATION,
                message: format!(
                    "The parameters {path}.Counts and {path}.Values must be specified together.",
                    path = datum_path(1)
                ),
            },
        },
        Row {
            case: "a publish carrying no datum at all",
            data: json!([]),
            expected: Expected::Refused {
                code: MISSING_PARAMETER,
                message: "At least one MetricDatum object must be present in the request."
                    .to_string(),
            },
        },
    ]
}

/// A schedule called `name` whose one occurrence is [`OCCURRENCE_IN`] seconds ahead,
/// pointed at the universal target with `input` as its request and `dead_letter` as the
/// queue a failed occurrence is reported to.
async fn given_schedule(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role: &str,
    input: &str,
    dead_letter: &str,
) {
    let (status, created) = scheduler(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(json!({
            "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": TARGET,
                "RoleArn": role,
                "Input": input,
                // A refusal of the request itself is the occurrence's last attempt whatever
                // the policy admits; the policy is stated all the same, so the report is of
                // an occurrence that retried nothing.
                "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 300 },
                "DeadLetterConfig": { "Arn": dead_letter },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
}

/// What one prepared row carries into the assertions.
struct Prepared {
    row: Row,
    /// The namespace this row alone publishes into, so one row's series is never another's.
    namespace: String,
    dead_letter_url: String,
    input: String,
    schedule: String,
}

/// Every row: the occurrence makes the `PutMetricData` call the universal target names with
/// `Target.Input` as its request — so an accepted publish is readable through CloudWatch's
/// own `GetMetricStatistics` and dead-letters nothing, and a refused one is reported on the
/// schedule's dead-letter queue under CloudWatch's own code and sentence while the
/// namespace it named holds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_cloudwatch_target_occurrence_publishes_or_is_dead_lettered() {
    let emulator = emulator_with_cloudwatch();
    let mut prepared = Vec::new();
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let namespace = format!("Scheduler/UniversalPut/{index}");
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, case, &format!("cw-dlq-{index}")).await;
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("cw-universal-role-{index}"),
            &[
                (SEND_MESSAGE, dead_letter_arn.as_str()),
                (PUT_METRIC_DATA, "*"),
            ],
        )
        .await;
        let input = json!({ "Namespace": namespace, "MetricData": row.data }).to_string();
        let schedule = format!("cw-universal-{index}");
        given_schedule(
            &emulator,
            case,
            &schedule,
            &role,
            &input,
            &dead_letter_arn,
        )
        .await;
        prepared.push(Prepared {
            row,
            namespace,
            dead_letter_url,
            input,
            schedule,
        });
    }

    // Each row's own assertion waits for the condition it expects; nothing is asserted
    // about how long the occurrence took.
    for state in &prepared {
        match state.row.expected {
            Expected::Landed(_) => assert_published(&emulator, state).await,
            Expected::Refused { .. } => assert_refused(&emulator, state).await,
        }
    }

    // Each accepted row's queue holds nothing and each refused row's holds that ONE report:
    // a refusal of the request itself is reported once.
    let deadline = Instant::now() + QUIET_WINDOW;
    while Instant::now() < deadline {
        for state in &prepared {
            let case = state.row.case;
            let expected = match state.row.expected {
                Expected::Landed(_) => 0,
                Expected::Refused { .. } => 1,
            };
            let held = received(&emulator, &state.dead_letter_url).await;
            assert_eq!(
                held.len(),
                expected,
                "case {case:?}: expected {expected} report(s) on the dead-letter queue, got \
                 {held:?}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `Sum` CloudWatch holds for this row's own series, read exactly as a client reads it.
async fn published_sum(emulator: &MultiServiceRouter, state: &Prepared) -> f64 {
    sum_in(emulator, &state.namespace, METRIC_NAME, DIMENSION, "fired").await
}

/// A row whose publish CloudWatch ACCEPTS: the datapoints it stated are in CloudWatch's own
/// store, read back through `GetMetricStatistics`.
async fn assert_published(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let Expected::Landed(expected) = state.row.expected else {
        return;
    };
    let deadline = Instant::now() + PATIENCE;
    loop {
        let sum = published_sum(emulator, state).await;
        if (sum - expected).abs() < f64::EPSILON {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the universal target to publish a Sum of {expected} into \
             {:?}, got {sum}",
            state.namespace
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A row whose publish CloudWatch REFUSES: the schedule's dead-letter queue holds one report
/// carrying the request the attempt made and the refusal that ended it, and the namespace the
/// request named holds no datapoint at all.
async fn assert_refused(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let Expected::Refused { code, ref message } = state.row.expected else {
        return;
    };
    let reported = messages_once(emulator, &state.dead_letter_url, 1, PATIENCE).await;
    let report = reported
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: nothing reached the dead-letter queue"));
    // The body is the request the attempt made of the invoked operation, which for a
    // universal target IS `Target.Input`.
    let expected: Value = serde_json::from_str(&state.input).expect("the row's Input is JSON");
    assert_eq!(
        body_document(report),
        expected,
        "case {case:?}: expected the dead-lettered request {expected}, got {report}"
    );
    let attribute = |name: &str| {
        report["MessageAttributes"][name]["StringValue"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(
        attribute("ERROR_CODE"),
        code,
        "case {case:?}: expected the code CloudWatch's own client names the class by, got \
         {report}"
    );
    assert_eq!(
        &attribute("ERROR_MESSAGE"),
        message,
        "case {case:?}: expected CloudWatch's own sentence, got {report}"
    );
    assert_eq!(
        attribute("TARGET_ARN"),
        TARGET,
        "case {case:?}: expected the universal target to be reported, got {report}"
    );
    assert_eq!(
        attribute("SCHEDULE_ARN"),
        format!(
            "arn:aws:scheduler:{REGION}:{}:schedule/default/{}",
            account_id(),
            state.schedule
        ),
        "case {case:?}: expected the schedule's own ARN to be reported, got {report}"
    );
    // The policy admitted no retry, so the report is of the occurrence's first and only
    // attempt, and the bound it names is the allowance that attempt spent.
    assert_eq!(
        attribute("RETRY_ATTEMPTS"),
        "0",
        "case {case:?}: expected no retry to be reported, got {report}"
    );
    assert_eq!(
        attribute("EXHAUSTED_RETRY_CONDITION"),
        MAXIMUM_RETRY_ATTEMPTS,
        "case {case:?}: expected the spent allowance to be named, got {report}"
    );
    // A refused publish ingests nothing — not even the well-formed datum of the same
    // batch — so the namespace it named holds no datapoint at all.
    let sum = published_sum(emulator, state).await;
    assert_eq!(
        sum, 0.0,
        "case {case:?}: expected the refused publish to leave {:?} empty, got a Sum of {sum}",
        state.namespace
    );
}
