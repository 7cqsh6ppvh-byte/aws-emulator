// SPDX-License-Identifier: CC0-1.0

//! A deployment alarm that a PUBLISHED SERIES moves into `ALARM`, rather than a caller forcing
//! its state: the whole alarm-driven rollout outcome driven the way a client drives it, by
//! publishing datapoints that breach the alarm's threshold while a rollout it watches is
//! deploying.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A rollout whose `deploymentConfiguration.alarms` turned the method on is WATCHED while it
//! > deploys, and Amazon ECS "considers the service deployment as failed when any of the alarms
//! > move to the `ALARM` state" (`ServiceDeploymentAlarms`) — whatever moved them there. So an
//! > alarm that its own series moves fails the rollout exactly as one a caller forces does: the
//! > rollout reaches `FAILED` with a reason naming the alarms that moved, and with
//! > `DeploymentAlarms$rollback` on, "the service is rolled back to the last deployment that
//! > completed successfully", whose rollout then reaches its own `COMPLETED` state while the
//! > failed rollout reads `ROLLBACK_SUCCESSFUL` with `alarms.status` `TRIGGERED`. A service in
//! > the same cluster whose own alarm's series is never published into completes its rollout.
//!
//! [`crate::deployment_alarm_rollback`] is the table over the configuration — `rollback` on and
//! off, the method turned off, an alarm that moved before the rollout, a composite alarm — with
//! each alarm moved by `SetAlarmState`. This suite is the other half of the same rule: the two
//! legs here differ along whether the alarm's SERIES is published into, which is the only thing
//! that decides whether the alarm moves at all, and the alarms are never written to — every
//! state they reach is the one CloudWatch's own evaluation of the datapoints this suite
//! publishes computes.
//!
//! Nothing here reaches into either state struct: every value asserted is read back through
//! `DescribeServices`, `DescribeServiceDeployments` and `DescribeAlarms`.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cloudwatch, count, create_cluster, list, ok, poll_until,
    seed_awsvpc_subnets, string,
};

/// The cluster both legs below run in.
const CLUSTER: &str = "alarmmetricrollout";

/// The task-definition family both legs roll revisions of.
const FAMILY: &str = "alarmmetricapp";

/// The custom namespace the alarms below watch a series in, and the metric inside it. A
/// namespace of this suite's own, so nothing another suite publishes reaches these alarms.
const NAMESPACE: &str = "AlarmMetricRollout/Test";
const METRIC: &str = "Errors";

/// The dimension that tells one leg's series from the other's, so a datapoint published for one
/// leg is not a datapoint of the other's alarm.
const DIMENSION: &str = "Leg";

/// `PutMetricAlarmInput$Period`, at the shortest an alarm may be evaluated on ("Valid values are
/// 10, 20, 30, and any multiple of 60"), with the fewest periods `EvaluationPeriods` may ask for
/// — so the span these alarms need to reach a verdict, which is also the bake the rollouts they
/// watch are held under, is the smallest a metric alarm has.
const PERIOD: i64 = 10;
const EVALUATION_PERIODS: i64 = 1;

/// `PutMetricAlarmInput$Threshold` and the value a breaching datapoint carries: "the value
/// against which the specified statistic is compared".
const THRESHOLD: f64 = 1.0;
const BREACHING_VALUE: f64 = 5.0;

/// The image every container names, and a program that stays up — so a task that is running is
/// still running while the rollout it belongs to is read.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";
const STAYS_UP: [&str; 3] = ["sh", "-c", "while true; do sleep 1; done"];

/// `Deployment$rolloutState` values these legs read.
const COMPLETED: &str = "COMPLETED";
const FAILED: &str = "FAILED";

/// `MetricAlarm$StateValue` of an alarm whose series does not breach its threshold, and of one
/// whose series does.
const OK_STATE: &str = "OK";
const ALARM_STATE: &str = "ALARM";

/// `ServiceDeploymentAlarms$status` of a monitor whose alarms fired.
const TRIGGERED: &str = "TRIGGERED";

/// The `ServiceDeploymentStatus` a rollout the alarms rolled back ends under.
const ROLLBACK_SUCCESSFUL: &str = "ROLLBACK_SUCCESSFUL";

/// `Deployment$rolloutStateReason` of a rollout its alarms failed, as the implementation words
/// it. Spelled out here rather than imported, so a wrong constant in the implementation cannot
/// make this pass.
fn failure_reason(alarms: &[&str]) -> String {
    format!("ECS deployment alarms: {} in ALARM state.", alarms.join(", "))
}

/// An emulator carrying Amazon ECS and CloudWatch — which owns the alarms a rollout is watched
/// by — on ONE shared engine, with the subnet every `awsvpc` placement below names in the
/// account's Amazon VPC records.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    seed_awsvpc_subnets(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One leg: a service with an alarm of its own over a series of its own, and whether this suite
/// publishes a BREACHING datapoint into that series while the leg's second rollout is deploying.
struct Leg {
    case: &'static str,
    service: &'static str,
    alarm: &'static str,
    /// The `Leg` dimension value this leg's series carries.
    dimension: &'static str,
    /// Whether the series is published into at all, which is the only difference between the
    /// two legs.
    fed: bool,
}

/// The two legs: the SUBJECT, whose series is published into, and the quiet TWIN, whose series
/// never is.
const LEGS: &[Leg] = &[
    Leg {
        case: "the subject, whose alarm's series breaches while its rollout deploys",
        service: "alarmmetricsubject",
        alarm: "alarm-metric-subject",
        dimension: "subject",
        fed: true,
    },
    Leg {
        case: "the quiet twin, whose alarm's series is never published into",
        service: "alarmmetrictwin",
        alarm: "alarm-metric-twin",
        dimension: "twin",
        fed: false,
    },
];

/// Create one leg's alarm through CloudWatch's own API, over that leg's own series.
///
/// `TreatMissingData` is `notBreaching` ("missing data points are treated as 'good' and within
/// the threshold", `PutMetricAlarmInput$TreatMissingData`), so a leg whose series is never
/// published into reads `OK` rather than waiting for data it will never get.
async fn create_alarm(router: &MultiServiceRouter, leg: &Leg) {
    cloudwatch(
        router,
        "PutMetricAlarm",
        json!({
            "AlarmName": leg.alarm,
            "Namespace": NAMESPACE,
            "MetricName": METRIC,
            "Dimensions": [{ "Name": DIMENSION, "Value": leg.dimension }],
            "Statistic": "Sum",
            "Period": PERIOD,
            "EvaluationPeriods": EVALUATION_PERIODS,
            "Threshold": THRESHOLD,
            "ComparisonOperator": "GreaterThanOrEqualToThreshold",
            "TreatMissingData": "notBreaching",
        }),
    )
    .await;
}

/// Publish breaching datapoints into one leg's series, through CloudWatch's own API — the only
/// write this suite makes towards an alarm's state.
///
/// Three instants at once: the window the clock is now in, and the two before it. A verdict is
/// only ever reported over a period that has CLOSED, so the earlier datapoints are ones the very
/// next evaluation grades, and the latest keeps the series breaching while the alarm is read.
async fn publish_breach(router: &MultiServiceRouter, leg: &Leg) {
    let now = ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64();
    #[allow(clippy::cast_precision_loss)]
    let period = PERIOD as f64;
    let data: Vec<Value> = [now - 2.0 * period, now - period, now]
        .into_iter()
        .map(|instant| {
            json!({
                "MetricName": METRIC,
                "Dimensions": [{ "Name": DIMENSION, "Value": leg.dimension }],
                "Timestamp": instant,
                "Value": BREACHING_VALUE,
                "Unit": "Count",
            })
        })
        .collect();
    cloudwatch(
        router,
        "PutMetricData",
        json!({ "Namespace": NAMESPACE, "MetricData": data }),
    )
    .await;
}

/// The `StateValue` CloudWatch reports for one alarm.
async fn alarm_state(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = cloudwatch(router, "DescribeAlarms", json!({ "AlarmNames": [name] })).await;
    list(&body, "MetricAlarms", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the alarm {name} back, got {body}"))
}

/// Register one revision of [`FAMILY`] that Fargate can run, carrying `revision` in its
/// container's environment so two revisions of the family differ, and answer its ARN.
async fn register(router: &MultiServiceRouter, revision: &str, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "requiresCompatibilities": ["FARGATE"],
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "command": STAYS_UP,
                "environment": [{ "name": "REVISION", "value": revision }],
            }],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// Read one service back through `DescribeServices`, as the members these legs assert on: the
/// revision the service is on, the counts it reports and each deployment's own rollout state.
/// A projection rather than the whole record, so what a wait reports when it gives up is the
/// values it was waiting on.
async fn describe(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    let service_view = list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"));
    let deployments: Vec<Value> = list(&service_view, "deployments", case)
        .iter()
        .map(|deployment| {
            json!({
                "id": deployment["id"],
                "taskDefinition": deployment["taskDefinition"],
                "rolloutState": deployment["rolloutState"],
                "rolloutStateReason": deployment["rolloutStateReason"],
                "status": deployment["status"],
            })
        })
        .collect();
    json!({
        "taskDefinition": service_view["taskDefinition"],
        "desiredCount": service_view["desiredCount"],
        "runningCount": service_view["runningCount"],
        "deployments": deployments,
    })
}

/// The service's current (`PRIMARY`) deployment, which is the first of the deployments it
/// reports.
fn primary(service_view: &Value, case: &str) -> Value {
    list(service_view, "deployments", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a deployment, got {service_view}"))
}

/// Read one service deployment back through `DescribeServiceDeployments`.
async fn describe_deployment(router: &MultiServiceRouter, arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServiceDeployments",
        json!({ "serviceDeploymentArns": [arn] }),
        case,
    )
    .await;
    list(&body, "serviceDeployments", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the rollout back, got {body}"))
}

/// RULE: an alarm its own published series moves into `ALARM` while a rollout it watches is
/// deploying fails that rollout and rolls the service back, and a leg whose series is never
/// published into completes.
#[tokio::test]
async fn a_breaching_series_fails_the_rollout_it_watches_and_rolls_the_service_back() {
    let router = emulator();
    create_cluster(&router, CLUSTER, "the cluster both legs run in").await;
    let first = register(&router, "1", "revisions").await;
    let second = register(&router, "2", "revisions").await;

    // Every leg's alarm, and a service on the revision both legs run — so each has a deployment
    // that completed successfully, the one a rollback puts back.
    for leg in LEGS {
        create_alarm(&router, leg).await;
        let mut request = json!({
            "cluster": CLUSTER,
            "serviceName": leg.service,
            "taskDefinition": first,
            "desiredCount": 1,
            "deploymentController": { "type": "ECS" },
            "deploymentConfiguration": {
                "alarms": {
                    "alarmNames": [leg.alarm],
                    "enable": true,
                    "rollback": true,
                },
            },
        });
        request["launchType"] = json!("FARGATE");
        request["networkConfiguration"] = awsvpc_network_configuration();
        ok(&router, "CreateService", request, leg.case).await;
    }

    // The steady state the first rollout reaches, which is what makes it "the last deployment
    // that completed successfully".
    for leg in LEGS {
        poll_until(
            leg.case,
            "the first rollout to complete with its task running",
            || describe(&router, leg.service, leg.case),
            |service_view| {
                let deployment = primary(service_view, "steady");
                list(service_view, "deployments", "steady").len() == 1
                    && string(&deployment, "rolloutState", "steady") == COMPLETED
                    && count(service_view, "runningCount", "steady") == 1
            },
        )
        .await;
    }

    // Both alarms read OK before either rollout starts: nothing has breached, and a missing
    // datapoint is "treated as 'good' and within the threshold".
    for leg in LEGS {
        poll_until(
            leg.case,
            "the alarm to read OK before the rollout starts",
            || alarm_state(&router, leg.alarm, leg.case),
            |alarm| alarm["StateValue"] == json!(OK_STATE),
        )
        .await;
    }

    // The second rollout, which every leg's alarm is watching.
    let mut rollouts = Vec::new();
    for leg in LEGS {
        let body = ok(
            &router,
            "UpdateService",
            json!({
                "cluster": CLUSTER,
                "service": leg.service,
                "taskDefinition": second,
            }),
            leg.case,
        )
        .await;
        rollouts.push(string(&body["service"], "currentServiceDeployment", leg.case));
    }

    // ...and the series of the leg that is fed, published into while that rollout deploys.
    for leg in LEGS.iter().filter(|leg| leg.fed) {
        publish_breach(&router, leg).await;
    }

    let subject = &LEGS[0];
    let subject_rollout = rollouts[0].clone();
    let twin = &LEGS[1];
    let twin_rollout = rollouts[1].clone();

    // The subject's alarm moves because its series breaches, and that fails the rollout the
    // alarm was watching. The series is republished at every look, so the alarm is graded over a
    // series that is still breaching rather than over one datapoint that aged out.
    // The subject's alarm moves because its series breaches, and that fails the rollout the
    // alarm was watching. The series is republished at every look, so the alarm is graded over a
    // series that is still breaching rather than over one datapoint that aged out.
    let failed = poll_until(
        subject.case,
        "the rollout the breaching series failed to reach the terminal FAILED state",
        || async {
            publish_breach(&router, subject).await;
            describe(&router, subject.service, subject.case).await
        },
        |service_view| {
            list(service_view, "deployments", "failed")
                .iter()
                .any(|deployment| string(deployment, "rolloutState", "failed") == FAILED)
        },
    )
    .await;
    let rejected = list(&failed, "deployments", subject.case)
        .into_iter()
        .find(|deployment| string(deployment, "rolloutState", subject.case) == FAILED)
        .unwrap_or_else(|| panic!("case {:?}: expected the failed rollout", subject.case));
    assert_eq!(
        string(&rejected, "rolloutStateReason", subject.case),
        failure_reason(&[subject.alarm]),
        "case {:?}: expected the reason to name the alarm that moved, got {rejected}",
        subject.case
    );
    assert_eq!(
        string(&rejected, "taskDefinition", subject.case),
        second,
        "case {:?}: expected the failed rollout to be the new revision's, got {rejected}",
        subject.case
    );

    // The alarm really did move, in CloudWatch's own account of it.
    let state = alarm_state(&router, subject.alarm, subject.case).await;
    assert_eq!(
        state["StateValue"],
        json!(ALARM_STATE),
        "case {:?}: expected the published series to have moved the alarm, got {state}",
        subject.case
    );

    // And the service is taken back to the revision that completed, whose rollback rollout
    // reaches its own steady state.
    let restored = first.clone();
    let rolled_back = poll_until(
        subject.case,
        "the service to be rolled back to the revision that completed, running the task count \
         it wants",
        || describe(&router, subject.service, subject.case),
        move |service_view| {
            let deployment = primary(service_view, "rolled back");
            list(service_view, "deployments", "rolled back").len() == 1
                && string(service_view, "taskDefinition", "rolled back") == restored
                && string(&deployment, "taskDefinition", "rolled back") == restored
                && string(&deployment, "rolloutState", "rolled back") == COMPLETED
                && count(service_view, "runningCount", "rolled back") == 1
        },
    )
    .await;
    assert_eq!(
        count(&rolled_back, "desiredCount", subject.case),
        1,
        "case {:?}: expected the rollback to leave the desired count alone, got {rolled_back}",
        subject.case
    );

    // The rollout the alarm failed, as a resource of its own.
    let record = describe_deployment(&router, &subject_rollout, subject.case).await;
    assert_eq!(
        string(&record, "status", subject.case),
        ROLLBACK_SUCCESSFUL,
        "case {:?}: expected the failed rollout to end rolled back, got {record}",
        subject.case
    );
    assert_eq!(
        string(&record["alarms"], "status", subject.case),
        TRIGGERED,
        "case {:?}: expected the alarms to report that they fired, got {record}",
        subject.case
    );
    assert_eq!(
        list(&record["alarms"], "triggeredAlarmNames", subject.case),
        vec![json!(subject.alarm)],
        "case {:?}: expected the alarm its series moved to be the one reported as triggered, \
         got {record}",
        subject.case
    );
    // `Rollback$serviceRevisionArn` is "the ARN of the service revision deployed as part of the
    // rollback", which is one of the revisions the failed rollout replaced.
    let restored_revision = string(&record["rollback"], "serviceRevisionArn", subject.case);
    assert!(
        list(&record, "sourceServiceRevisions", subject.case)
            .iter()
            .any(|revision| string(revision, "arn", subject.case) == restored_revision),
        "case {:?}: expected the rollback to put back one of the rollout's source revisions, \
         got {record}",
        subject.case
    );

    // The quiet twin: nothing published into its series, so its alarm never moved and its
    // rollout completed on the new revision.
    let wanted = second.clone();
    let completed = poll_until(
        twin.case,
        "the rollout of a leg whose series is never published into to complete",
        || describe(&router, twin.service, twin.case),
        move |service_view| {
            let deployment = primary(service_view, "completed");
            list(service_view, "deployments", "completed").len() == 1
                && string(service_view, "taskDefinition", "completed") == wanted
                && string(&deployment, "rolloutState", "completed") == COMPLETED
                && count(service_view, "runningCount", "completed") == 1
        },
    )
    .await;
    assert_ne!(
        string(&primary(&completed, twin.case), "rolloutState", twin.case),
        FAILED,
        "case {:?}: expected the rollout to reach its steady state, got {completed}",
        twin.case
    );
    let quiet = alarm_state(&router, twin.alarm, twin.case).await;
    assert_eq!(
        quiet["StateValue"],
        json!(OK_STATE),
        "case {:?}: expected the alarm of a series nothing published into to stay OK, got \
         {quiet}",
        twin.case
    );
    let twin_record = describe_deployment(&router, &twin_rollout, twin.case).await;
    assert!(
        list(&twin_record["alarms"], "triggeredAlarmNames", twin.case).is_empty(),
        "case {:?}: expected no alarm to be reported as triggered, got {twin_record}",
        twin.case
    );
}
