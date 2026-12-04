// SPDX-License-Identifier: CC0-1.0

//! The WINDOW the CloudWatch alarms of `deploymentConfiguration.alarms` hold a rollout open
//! over, as the alarms' OWN evaluation configuration sizes it — the span inside which a client
//! polling `DescribeServices` reaches a verdict about the revision a release put out.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A rollout whose `deploymentConfiguration.alarms` turned the method on is held open —
//! > `Deployment$rolloutState` `IN_PROGRESS`, the rollout's `alarms.status` `MONITORING` — past
//! > the instant its tasks are in place, because an alarm reports what the revision now running
//! > is doing only once it has graded the series it watches: "after this percentage of tasks is
//! > healthy and the bake time elapses, Amazon ECS completes the deployment"
//! > (`DeploymentEarlySuccessCriteria$healthyPercent`). That bake is the span the alarms
//! > `alarmNames` names need to reach a verdict, taken from THEIR own evaluation configuration
//! > — the longest of them where the member names several — after which the rollout reaches
//! > `COMPLETED` with `runningCount` at the count the service wants and a single deployment,
//! > and Amazon ECS "considers the service deployment as failed when any of the alarms move to
//! > the `ALARM` state" (`ServiceDeploymentAlarms`) INSIDE that window. A configuration that
//! > turns the method off, and one naming alarms CloudWatch holds none of, waits for no verdict
//! > at all: there is nothing to wait for, so such a rollout completes as soon as its tasks are
//! > in place and no alarm that moves afterwards can fail it.
//!
//! The rows differ along what the rule generalises over: the EVALUATION CONFIGURATION of the
//! alarms a rollout names — the period they grade and the number of periods they grade over,
//! which is what decides how long their verdict takes — the COUNT of names `alarmNames` carries,
//! since several alarms have several spans and the watch has to outlast all of them, whether the
//! method is enabled at all, and whether CloudWatch holds an alarm of the name at all. Every
//! other suite over this method ([`crate::deployment_alarm_rollback`],
//! [`crate::deployment_alarm_metric_rollback`], [`crate::deployment_alarm_metric_breach_rollback`])
//! configures one single evaluation configuration and varies where the failure leaves the
//! service; this one is the other half of the same rule — what the configuration of the alarms
//! themselves owes the rollout they watch.
//!
//! Every row is failed with no rollback configured (`DeploymentAlarms$rollback` off), because
//! the rollout these rows are watched on is each service's FIRST: there is no earlier revision
//! for a rollback to put back, and where a rollback DOES leave the service is the table in
//! [`crate::deployment_alarm_rollback`].
//!
//! Nothing here reaches into either state struct: every value asserted is read back through
//! `DescribeServices` and `DescribeServiceDeployments`, and every alarm is created and moved
//! through CloudWatch's own API.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cloudwatch, count, create_cluster, describe_service_deployment, emulator_with_cloudwatch, list,
    ok, poll_until, register_capacity, string,
};

/// The cluster every service below runs in.
const CLUSTER: &str = "alarmwindow";

/// The task-definition family every service below runs one revision of.
const FAMILY: &str = "alarmwindowapp";

/// The image every container names, and a program that stays up — so a task that is running is
/// still running while the rollout it belongs to is read.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const STAYS_UP: [&str; 3] = ["sh", "-c", "while true; do sleep 1; done"];

/// The series every alarm below grades. Nothing publishes into it, so an alarm's state only ever
/// moves because this suite moves it.
const NAMESPACE: &str = "AlarmWatchWindow/Test";
const METRIC: &str = "Errors";

/// `Deployment$rolloutState` values these rows read
/// (`smithy_query(query="shape", shape="DeploymentRolloutState")` -> COMPLETED | FAILED |
/// IN_PROGRESS). Spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make a test pass.
const COMPLETED: &str = "COMPLETED";
const FAILED: &str = "FAILED";
const IN_PROGRESS: &str = "IN_PROGRESS";

/// The `ServiceDeploymentRollbackMonitorsStatus` members these rows read
/// (`smithy_query(query="shape", shape="ServiceDeploymentRollbackMonitorsStatus")` ->
/// TRIGGERED, MONITORING, MONITORING_COMPLETE, DISABLED).
const MONITORING: &str = "MONITORING";
const MONITORING_COMPLETE: &str = "MONITORING_COMPLETE";
const TRIGGERED: &str = "TRIGGERED";
const DISABLED: &str = "DISABLED";

/// The `ServiceDeploymentStatus` a rollout that was failed with no rollback configured ends
/// under.
const STOPPED: &str = "STOPPED";

/// `PutMetricAlarmInput$Period` at its shortest ("Valid values are 10, 20, 30, and any multiple
/// of 60") with the fewest periods `EvaluationPeriods` may be asked for, so the verdict these
/// alarms need is the SHORTEST a metric alarm has.
const SHORT_PERIOD: i64 = 10;
const SHORT_EVALUATION_PERIODS: i64 = 1;

/// A one-minute period graded over five of them — an ordinary alarm an operator wires a
/// deployment onto, whose verdict takes many times the shortest one's. The rows configured on it
/// are still deploying at the instant a row configured on the shortest span has long completed,
/// which is what makes the watch the ALARMS' span rather than one span for every rollout.
const LONG_PERIOD: i64 = 60;
const LONG_EVALUATION_PERIODS: i64 = 5;

/// `PutMetricAlarmInput$Threshold`: nothing is published into the series these alarms grade, so
/// the threshold is never crossed by data.
const THRESHOLD: f64 = 1.0;

/// `Deployment$rolloutStateReason` of a rollout its alarms failed, as the implementation words
/// it: fixed text stating what the method detected, with the alarms that moved named.
fn failure_reason(alarms: &[&str]) -> String {
    format!("ECS deployment alarms: {} in ALARM state.", alarms.join(", "))
}

/// The `statusReason` of a rollout the alarms failed with no rollback configured.
fn stopped_reason(alarms: &[&str]) -> String {
    format!(
        "Service deployment stopped because CloudWatch alarm(s) {} moved to the ALARM state.",
        alarms.join(", ")
    )
}

/// One alarm a row's `DeploymentAlarms$alarmNames` names: the evaluation configuration it is
/// created under, which is what decides how long its verdict takes, and whether CloudWatch is
/// asked to hold an alarm of that name AT ALL.
struct Alarm {
    name: &'static str,
    period: i64,
    evaluation_periods: i64,
    created: bool,
}

/// What the alarms a row names owe the rollout they watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Watch {
    /// A watch of the span those alarms need: the rollout completes at the end of it.
    Spans,
    /// A watch that is still standing once a row watched by the shortest-span alarm has
    /// completed, so an alarm that moves then still finds the rollout deploying.
    Holds,
    /// No watch at all: there is no verdict to wait for, so the rollout completes as soon as its
    /// tasks are in place.
    Unwatched,
}

/// One row: a service, the alarms its deployment configuration names, whether the method is
/// enabled, what that owes its rollout, and which of those alarms this suite moves into `ALARM`
/// once every row whose watch has an end has reached it.
struct Row {
    case: &'static str,
    service: &'static str,
    alarms: &'static [Alarm],
    /// `DeploymentAlarms$enable`.
    enable: bool,
    watch: Watch,
    fire: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one alarm graded over the shortest span a metric alarm has",
        service: "alarmwindowshort",
        alarms: &[Alarm {
            name: "window-short",
            period: SHORT_PERIOD,
            evaluation_periods: SHORT_EVALUATION_PERIODS,
            created: true,
        }],
        enable: true,
        watch: Watch::Spans,
        fire: None,
    },
    Row {
        case: "one alarm graded over five one-minute periods",
        service: "alarmwindowheld",
        alarms: &[Alarm {
            name: "window-held",
            period: LONG_PERIOD,
            evaluation_periods: LONG_EVALUATION_PERIODS,
            created: true,
        }],
        enable: true,
        watch: Watch::Holds,
        fire: Some("window-held"),
    },
    Row {
        case: "two alarms, the slower of which the watch has to outlast",
        service: "alarmwindowlongest",
        alarms: &[
            Alarm {
                name: "window-pair-fast",
                period: SHORT_PERIOD,
                evaluation_periods: SHORT_EVALUATION_PERIODS,
                created: true,
            },
            Alarm {
                name: "window-pair-slow",
                period: LONG_PERIOD,
                evaluation_periods: LONG_EVALUATION_PERIODS,
                created: true,
            },
        ],
        enable: true,
        // The watch outlasts the SLOWER of the two, so the FASTER one still finds the rollout
        // deploying when it moves.
        watch: Watch::Holds,
        fire: Some("window-pair-fast"),
    },
    Row {
        case: "a slow alarm the configuration names without enabling the method",
        service: "alarmwindowoff",
        alarms: &[Alarm {
            name: "window-off",
            period: LONG_PERIOD,
            evaluation_periods: LONG_EVALUATION_PERIODS,
            created: true,
        }],
        enable: false,
        watch: Watch::Unwatched,
        fire: Some("window-off"),
    },
    Row {
        case: "an enabled alarm name CloudWatch holds no alarm under",
        service: "alarmwindowabsent",
        alarms: &[Alarm {
            name: "window-absent",
            period: SHORT_PERIOD,
            evaluation_periods: SHORT_EVALUATION_PERIODS,
            created: false,
        }],
        enable: true,
        watch: Watch::Unwatched,
        fire: None,
    },
];

/// The names one row's `alarmNames` carries.
fn alarm_names(row: &Row) -> Vec<&'static str> {
    row.alarms.iter().map(|alarm| alarm.name).collect()
}

/// Create the alarms one row names that CloudWatch is asked to hold, through CloudWatch's own
/// API, each under its own evaluation configuration.
async fn create_alarms(router: &MultiServiceRouter, row: &Row) {
    for alarm in row.alarms.iter().filter(|alarm| alarm.created) {
        cloudwatch(
            router,
            "PutMetricAlarm",
            json!({
                "AlarmName": alarm.name,
                "Namespace": NAMESPACE,
                "MetricName": METRIC,
                "Statistic": "Sum",
                "Period": alarm.period,
                "EvaluationPeriods": alarm.evaluation_periods,
                "Threshold": THRESHOLD,
                "ComparisonOperator": "GreaterThanOrEqualToThreshold",
            }),
        )
        .await;
    }
}

/// Move one alarm into its `ALARM` state through CloudWatch's own API — the one write these rows
/// make to an alarm.
async fn fire_alarm(router: &MultiServiceRouter, name: &str) {
    cloudwatch(
        router,
        "SetAlarmState",
        json!({
            "AlarmName": name,
            "StateValue": "ALARM",
            "StateReason": "the rollout under test is being failed by this alarm",
        }),
    )
    .await;
}

/// Register the one revision every row runs, and answer its ARN.
async fn register(router: &MultiServiceRouter, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "memory": 128,
                "essential": true,
                "command": STAYS_UP,
            }],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// Read one service back through `DescribeServices`.
async fn describe(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// The service's current (`PRIMARY`) deployment, which is the first of the deployments it
/// reports.
fn primary(service: &Value, case: &str) -> Value {
    list(service, "deployments", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a deployment, got {service}"))
}

/// The names `triggeredAlarmNames` reports for one rollout.
fn triggered_names(deployment: &Value, case: &str) -> Vec<String> {
    list(&deployment["alarms"], "triggeredAlarmNames", case)
        .into_iter()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect()
}

/// RULE: the watch a rollout's own `deploymentConfiguration.alarms` hold it under lasts the span
/// those alarms need to reach a verdict — the longest of them — and a rollout watched by no alarm
/// at all waits for nothing.
#[tokio::test]
async fn a_rollout_is_watched_for_the_span_its_own_alarms_need_to_reach_a_verdict() {
    let router = emulator_with_cloudwatch();
    create_cluster(&router, CLUSTER, "alarm watch windows").await;
    // The capacity every row's task is placed on.
    register_capacity(&router, CLUSTER, "alarm watch windows").await;
    let revision = register(&router, "the revision every row releases").await;

    // Every row's alarms, and the service whose first rollout they watch.
    let mut rollouts = Vec::new();
    for row in ROWS {
        create_alarms(&router, row).await;
        let body = ok(
            &router,
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": row.service,
                "taskDefinition": revision,
                "desiredCount": 1,
                "launchType": "EC2",
                "deploymentController": { "type": "ECS" },
                "deploymentConfiguration": {
                    "alarms": {
                        "alarmNames": alarm_names(row),
                        "enable": row.enable,
                        // The rollout these rows are watched on is each service's first, which
                        // has no earlier revision to be put back.
                        "rollback": false,
                    },
                },
            }),
            row.case,
        )
        .await;
        rollouts.push(string(&body["service"], "currentServiceDeployment", row.case));
    }

    // The configuration is held as it was stated, and reported back member for member.
    for row in ROWS {
        let service = describe(&router, row.service, row.case).await;
        let alarms = &service["deploymentConfiguration"]["alarms"];
        assert_eq!(
            list(alarms, "alarmNames", row.case),
            alarm_names(row)
                .iter()
                .map(|name| json!(name))
                .collect::<Vec<Value>>(),
            "case {:?}: expected the alarms the configuration named, got {alarms}",
            row.case
        );
        assert_eq!(
            alarms["enable"],
            json!(row.enable),
            "case {:?}: expected the configuration's own enable flag, got {alarms}",
            row.case
        );
        assert_eq!(
            alarms["rollback"],
            json!(false),
            "case {:?}: expected the configuration's own rollback flag, got {alarms}",
            row.case
        );
    }

    // Every row whose watch HAS an end reaches it: the rollout completes with the task set the
    // service wants and one deployment, and its alarms have nothing left to watch. A row watched
    // by an alarm nothing holds reaches this too — there is no verdict to wait for — which is
    // what keeps a client from waiting on one that cannot come.
    for (index, row) in ROWS.iter().enumerate() {
        if row.watch == Watch::Holds {
            continue;
        }
        let wanted = revision.clone();
        let service = poll_until(
            row.case,
            "the rollout to complete at the end of the watch its own alarms hold it under, \
             running the task count the service wants",
            || describe(&router, row.service, row.case),
            move |service| {
                let deployment = primary(service, "settled");
                list(service, "deployments", "settled").len() == 1
                    && string(&deployment, "rolloutState", "settled") == COMPLETED
                    && string(&deployment, "taskDefinition", "settled") == wanted
                    && count(service, "runningCount", "settled") == 1
            },
        )
        .await;
        assert_eq!(
            count(&service, "desiredCount", row.case),
            count(&service, "runningCount", row.case),
            "case {:?}: expected the completed rollout to be running the count it wants, got \
             {service}",
            row.case
        );
        let record = describe_service_deployment(&router, &rollouts[index], row.case).await;
        assert_eq!(
            string(&record["alarms"], "status", row.case),
            if row.enable {
                MONITORING_COMPLETE
            } else {
                DISABLED
            },
            "case {:?}: expected the alarms of a completed rollout to report the end of their \
             watch, got {record}",
            row.case
        );
        assert!(
            triggered_names(&record, row.case).is_empty(),
            "case {:?}: nothing moved an alarm of this rollout, so none is triggered, got \
             {record}",
            row.case
        );
    }

    // Every row watched by a SLOWER alarm is still deploying at that same instant, with its task
    // set already in place: the watch outlasts the span the shortest-span row has just finished
    // waiting out, because it is the span of the alarms THIS rollout names.
    for (index, row) in ROWS.iter().enumerate() {
        if row.watch != Watch::Holds {
            continue;
        }
        let service = poll_until(
            row.case,
            "the rollout's task set to be in place while its alarms are still watching it",
            || describe(&router, row.service, row.case),
            |service| count(service, "runningCount", "watched") == 1,
        )
        .await;
        let deployment = primary(&service, row.case);
        assert_eq!(
            string(&deployment, "rolloutState", row.case),
            IN_PROGRESS,
            "case {:?}: expected a rollout whose alarms are still watching it not to have \
             completed, got {service}",
            row.case
        );
        let record = describe_service_deployment(&router, &rollouts[index], row.case).await;
        assert_eq!(
            string(&record["alarms"], "status", row.case),
            MONITORING,
            "case {:?}: expected the alarms of a rollout they are still watching to report that \
             they are, got {record}",
            row.case
        );
    }

    // The alarms move HERE — after every watch with an end has ended, so an alarm that fails a
    // rollout now is one whose own window is still open.
    for row in ROWS {
        if let Some(name) = row.fire {
            fire_alarm(&router, name).await;
        }
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let Some(fired) = row.fire else {
            continue;
        };
        match row.watch {
            // An alarm that moved inside the window fails the rollout it was watching, naming
            // the alarm that moved and no other of the row's names.
            Watch::Holds => {
                let service = poll_until(
                    case,
                    "the rollout to reach the terminal FAILED state its watching alarm earns it",
                    || describe(&router, row.service, case),
                    |service| string(&primary(service, "failed"), "rolloutState", "failed") == FAILED,
                )
                .await;
                let deployment = primary(&service, case);
                assert_eq!(
                    string(&deployment, "rolloutStateReason", case),
                    failure_reason(&[fired]),
                    "case {case:?}: expected the reason to name the alarm that moved, got \
                     {deployment}"
                );
                let record = describe_service_deployment(&router, &rollouts[index], case).await;
                assert_eq!(
                    string(&record, "status", case),
                    STOPPED,
                    "case {case:?}: with no rollback configured the rollout ends where it \
                     stands, got {record}"
                );
                assert_eq!(
                    string(&record, "statusReason", case),
                    stopped_reason(&[fired]),
                    "case {case:?}: expected the end to name the alarm that moved, got {record}"
                );
                assert_eq!(
                    string(&record["alarms"], "status", case),
                    TRIGGERED,
                    "case {case:?}: expected the alarms to report that they fired, got {record}"
                );
                assert_eq!(
                    triggered_names(&record, case),
                    vec![fired.to_string()],
                    "case {case:?}: expected the alarm that moved to be the only one reported as \
                     triggered, got {record}"
                );
            }
            // And one that moved with nothing watching it fails nothing: the rollout it was
            // named on had already completed, and the pass that failed the rows above read this
            // alarm in the same breath.
            Watch::Unwatched | Watch::Spans => {
                let service = describe(&router, row.service, case).await;
                let deployment = primary(&service, case);
                assert_eq!(
                    string(&deployment, "rolloutState", case),
                    COMPLETED,
                    "case {case:?}: an alarm nothing was watching with cannot fail a completed \
                     rollout, got {service}"
                );
                let record = describe_service_deployment(&router, &rollouts[index], case).await;
                assert!(
                    triggered_names(&record, case).is_empty(),
                    "case {case:?}: expected no alarm of a rollout nothing watched to be \
                     reported as triggered, got {record}"
                );
            }
        }
    }
}
