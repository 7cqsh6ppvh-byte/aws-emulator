// SPDX-License-Identifier: CC0-1.0

//! A Container Insights cluster's PER-SERVICE task counts follow the count the most recent
//! ACCEPTED `UpdateService` set — and a REFUSED one moves neither the service nor its series.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A service "runs and maintains your desired number of tasks from a specified task
//! > definition", so `Service$runningCount` converges on the `Service$desiredCount` the caller
//! > asked for, whichever call asked for it. A cluster whose `containerInsights` setting is on
//! > publishes those two counts of each of its services as the `DesiredTaskCount` and
//! > `RunningTaskCount` series of the Container Insights namespace, dimensioned `ClusterName`
//! > and `ServiceName` with the unit `Count`. Both therefore FOLLOW the count the most recent
//! > ACCEPTED `UpdateService` set, whichever direction it moved it in, and neither ever reads a
//! > count that service was not asked for: an `UpdateService` the operation REFUSES writes
//! > nothing, so the service goes on wanting the count it already held and its
//! > `DesiredTaskCount` goes on reading only that count.
//!
//! The docs the rule is read off:
//!
//! * `CreateService`: a service "runs and maintains your desired number of tasks from a
//!   specified task definition"; `Service$desiredCount` is "The desired number of
//!   instantiations of the task definition to keep running on the service".
//! * `Service$runningCount`: "The number of tasks in the cluster that are in the RUNNING
//!   state"; `Service$pendingCount`: "The number of tasks in the cluster that are in the
//!   PENDING state".
//! * `UpdateService`: "You can add to or subtract from the number of instantiations of a task
//!   definition in a service by specifying the cluster that the service is running in and a new
//!   desiredCount parameter", refused with `InvalidParameterException` ("The specified parameter
//!   isn't valid") at HTTP 400.
//! * `CreateCluster$settings` / `ClusterSetting`: `containerInsights` is what turns the
//!   collection on for a cluster.
//!
//! The rows span what the rule generalises over: WHICH DIRECTION the accepted update moves the
//! count (up, down, down to none, and to the very count the service already held) and whether
//! the update is accepted AT ALL (one row's update is refused, so the count it reaches is the
//! one it started from). The recorded instance — one service raised from 1 to 2 — is one row of
//! it.
//!
//! Every count is waited for as a CONDITION rather than slept for: placing the tasks and
//! bringing them up is the clock's work. Nothing here reaches into a state struct — the
//! cluster, the revision and the services are created through Amazon ECS's own front door, the
//! counts are read back through `DescribeServices` and `ListTasks`, and the series through
//! CloudWatch's own `GetMetricStatistics`.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cloudwatch, count, emulator_with_cloudwatch_and_logs, list, ok,
    poll_until, refusal, string, POLL_BUDGET, POLL_INTERVAL,
};

/// The cluster every row's service runs in, and the task-definition family they all run.
const CLUSTER: &str = "insights-updated-counts";
const FAMILY: &str = "insightsupdatedcounts";

/// The container every row's revision declares, the image it names and the program it runs: a
/// wait with nothing else to do, which is how the container of a maintained service stays up.
const CONTAINER: &str = "app";
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";
const STAYS_UP: [&str; 3] = ["sh", "-c", "sleep 3600"];

/// The namespace Amazon ECS publishes Container Insights metrics in, the two service-level
/// counts this suite reads, the dimensions they carry and the unit they are published in —
/// spelled out here rather than imported, so a wrong constant in the implementation cannot make
/// this test pass.
///
/// SOURCE: the CloudWatch User Guide's "Amazon ECS Container Insights metrics" table, the rows
/// whose dimension set is `ClusterName, ServiceName`.
const NAMESPACE: &str = "ECS/ContainerInsights";
const RUNNING_TASK_COUNT: &str = "RunningTaskCount";
const DESIRED_TASK_COUNT: &str = "DesiredTaskCount";
const CLUSTER_DIMENSION: &str = "ClusterName";
const SERVICE_DIMENSION: &str = "ServiceName";
const COUNT_UNIT: &str = "Count";

/// The resolution those series are published at, in seconds.
const PERIOD_SECONDS: i64 = 60;

/// The refusal class `UpdateService` declares for a `desiredCount` below its bound, and the
/// fixed sentence it carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";
const TASK_COUNT_NEGATIVE: &str = "Task count can not be lesser than 0";

/// What one row asks of `UpdateService` after its service has converged on the count it was
/// created with.
#[derive(Debug, Clone, Copy)]
enum Update {
    /// A count the operation takes, which the service then converges on.
    Accepted(i64),
    /// A count the operation refuses, which writes nothing at all.
    Refused(i64),
}

/// One row: a service of the one cluster, the count it is created with and the update made on
/// it.
#[derive(Debug)]
struct Row {
    case: &'static str,
    service: &'static str,
    created: i64,
    update: Update,
}

const ROWS: &[Row] = &[
    Row {
        case: "a count the update RAISES",
        service: "updated-raised",
        created: 1,
        update: Update::Accepted(3),
    },
    Row {
        case: "a count the update LOWERS",
        service: "updated-lowered",
        created: 3,
        update: Update::Accepted(1),
    },
    Row {
        case: "a count the update takes to NONE",
        service: "updated-none",
        created: 2,
        update: Update::Accepted(0),
    },
    Row {
        case: "a count the update sets to the one already held",
        service: "updated-same",
        created: 1,
        update: Update::Accepted(1),
    },
    Row {
        case: "a count below its bound, which the update is REFUSED for",
        service: "updated-refused",
        created: 2,
        update: Update::Refused(-1),
    },
];

impl Row {
    /// The count this row's service finally wants: the accepted update's, and the created count
    /// for the row whose update is refused — a refusal writes nothing.
    fn wanted(&self) -> i64 {
        match self.update {
            Update::Accepted(count) => count,
            Update::Refused(_) => self.created,
        }
    }
}

/// One row's service, as `DescribeServices` reports it.
async fn describe(router: &MultiServiceRouter, row: &Row) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [row.service] }),
        row.case,
    )
    .await;
    assert!(
        list(&body, "failures", row.case).is_empty(),
        "case {:?}: DescribeServices must report no failure, got {body}",
        row.case
    );
    list(&body, "services", row.case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {:?}: expected the service back, got {body}", row.case))
}

/// That same service once it wants `wanted` tasks and holds exactly that many RUNNING with
/// nothing still coming up — waited for rather than slept for, because where the task set is
/// left is the clock's.
async fn converged(router: &MultiServiceRouter, row: &Row, wanted: i64) -> Value {
    let settled = poll_until(
        row.case,
        &format!("desiredCount {wanted} with runningCount {wanted} and pendingCount 0"),
        || describe(router, row),
        |service| {
            service["desiredCount"].as_i64() == Some(wanted)
                && service["runningCount"].as_i64() == Some(wanted)
                && service["pendingCount"].as_i64().unwrap_or(0) == 0
        },
    )
    .await;
    assert_eq!(
        (
            count(&settled, "desiredCount", row.case),
            count(&settled, "runningCount", row.case),
            count(&settled, "pendingCount", row.case),
        ),
        (wanted, wanted, 0),
        "case {:?}: expected a service wanting, running and pending {wanted}/{wanted}/0, got \
         {settled}",
        row.case
    );
    settled
}

/// The ARNs of one row's tasks that are wanted RUNNING, sorted, with each asserted to BE
/// running: the tasks the counts above are a count OF.
async fn running_tasks(router: &MultiServiceRouter, row: &Row) -> Vec<String> {
    let case = row.case;
    let listed = ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": row.service,
            "desiredStatus": "RUNNING",
        }),
        case,
    )
    .await;
    let arns: Vec<Value> = list(&listed, "taskArns", case);
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    let mut held = Vec::new();
    for task in list(&described, "tasks", case) {
        assert_eq!(
            (
                task["lastStatus"].as_str(),
                task["desiredStatus"].as_str(),
                task["launchType"].as_str(),
            ),
            (Some("RUNNING"), Some("RUNNING"), Some("FARGATE")),
            "case {case:?}: expected a RUNNING Fargate task of the service, got {task}"
        );
        held.push(string(&task, "taskArn", case));
    }
    held.sort();
    held
}

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Every datapoint CloudWatch holds of one service's `metric`, read the way a client reads it:
/// the cluster-and-service dimension pair, at the one-minute period those series are published
/// at.
async fn datapoints(router: &MultiServiceRouter, service: &str, metric: &str) -> Vec<Value> {
    let now = epoch_seconds();
    let stats = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [
                { "Name": CLUSTER_DIMENSION, "Value": CLUSTER },
                { "Name": SERVICE_DIMENSION, "Value": service },
            ],
            "StartTime": now - 1800.0,
            "EndTime": now + 60.0,
            "Period": PERIOD_SECONDS,
            "Statistics": ["Maximum", "Minimum"],
        }),
    )
    .await;
    stats["Datapoints"].as_array().cloned().unwrap_or_default()
}

/// One statistic of a datapoint, which a series that carries the statistic a read ASKED for
/// always reports.
fn statistic(point: &Value, name: &str, metric: &str, case: &str) -> f64 {
    point[name].as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: expected a {name} on every {metric} datapoint, got {point}")
    })
}

/// The datapoint of a series standing at the LATEST instant: the minute the series is reading
/// NOW, which is the one a count the service has just been moved to has to show up in. A
/// datapoint from an earlier minute may still be reading a count the service has since left, so
/// a wait keyed on the whole series could be satisfied by the ramp-up rather than by the move.
fn latest(points: &[Value]) -> Option<&Value> {
    points
        .iter()
        .filter(|point| point["Timestamp"].as_f64().is_some())
        .max_by(|left, right| {
            left["Timestamp"]
                .as_f64()
                .unwrap_or(f64::MIN)
                .total_cmp(&right["Timestamp"].as_f64().unwrap_or(f64::MIN))
        })
}

/// Wait until the LATEST minute of one service's `metric` series `settled` on the count the
/// service converged on, and answer every datapoint of the series as it then stands.
async fn series_settled(
    router: &MultiServiceRouter,
    row: &Row,
    metric: &str,
    what: &str,
    settled: impl Fn(f64, f64) -> bool,
) -> Vec<Value> {
    let case = row.case;
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let points = datapoints(router, row.service, metric).await;
        let reached = latest(&points).is_some_and(|point| {
            match (point["Minimum"].as_f64(), point["Maximum"].as_f64()) {
                (Some(low), Some(high)) => settled(low, high),
                _ => false,
            }
        });
        if reached {
            return points;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the latest {metric} minute of {} to {what}, got {points:?}",
            row.service
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert every datapoint of a series reads one of the counts in `held`, and carries the unit a
/// count of tasks is published in.
fn assert_reads_only(points: &[Value], metric: &str, held: &[f64], case: &str) {
    for point in points {
        for name in ["Maximum", "Minimum"] {
            let read = statistic(point, name, metric, case);
            assert!(
                held.contains(&read),
                "case {case:?}: a {metric} {name} reads one of the counts the service held \
                 ({held:?}), got {point}"
            );
        }
        assert_eq!(
            point["Unit"],
            json!(COUNT_UNIT),
            "case {case:?}: expected {metric} in {COUNT_UNIT}, got {point}"
        );
    }
}

/// RULE: both Container Insights task-count series of a service follow the count the most
/// recent accepted `UpdateService` set, and a refused one moves neither.
#[tokio::test]
async fn insights_task_counts_follow_each_accepted_update() {
    let router = emulator_with_cloudwatch_and_logs();

    ok(
        &router,
        "CreateCluster",
        json!({
            "clusterName": CLUSTER,
            "settings": [{ "name": "containerInsights", "value": "enabled" }],
        }),
        "the cluster every row's service runs in",
    )
    .await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "command": STAYS_UP,
            }],
        }),
        "the revision every row's service runs",
    )
    .await;

    // Every row's service is created up front, so the clock-owed work of all of them falls due
    // at once rather than one row's wait after another's.
    for row in ROWS {
        let created = ok(
            &router,
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": row.service,
                "taskDefinition": FAMILY,
                "desiredCount": row.created,
                "launchType": "FARGATE",
                "networkConfiguration": awsvpc_network_configuration(),
            }),
            row.case,
        )
        .await;
        assert_eq!(
            created["service"]["desiredCount"].as_i64(),
            Some(row.created),
            "case {:?}: the create keeps the count the caller asked for, got {created}",
            row.case
        );
    }

    // What each service is BEFORE the update reaches it: converged on the count it was created
    // with, holding one task per task it wants, with its running series reading that count while
    // the service is standing at it — so the largest count a row that LOWERS its count ever held
    // is observed where it really stood rather than inferred from the series afterwards.
    let mut before: Vec<Vec<String>> = Vec::new();
    for row in ROWS {
        converged(&router, row, row.created).await;
        let created = row.created as f64;
        series_settled(
            &router,
            row,
            RUNNING_TASK_COUNT,
            &format!("read {created}, the count the create asked for"),
            |low, high| low == created || high == created,
        )
        .await;
        let held = running_tasks(&router, row).await;
        assert_eq!(
            held.len() as i64,
            row.created,
            "case {:?}: the service holds one task per task it wants, got {held:?}",
            row.case
        );
        before.push(held);
    }

    // The update itself: the accepted ones keep the count they were given, and the refused one
    // earns its modelled class and sentence and leaves the service exactly as it was.
    for (row, held) in ROWS.iter().zip(&before) {
        let case = row.case;
        match row.update {
            Update::Accepted(wanted) => {
                let updated = ok(
                    &router,
                    "UpdateService",
                    json!({
                        "cluster": CLUSTER,
                        "service": row.service,
                        "desiredCount": wanted,
                    }),
                    case,
                )
                .await;
                assert_eq!(
                    updated["service"]["desiredCount"].as_i64(),
                    Some(wanted),
                    "case {case:?}: the accepted update keeps the count it asked for, got \
                     {updated}"
                );
            }
            Update::Refused(asked) => {
                let (code, message) = refusal(
                    &router,
                    "UpdateService",
                    json!({
                        "cluster": CLUSTER,
                        "service": row.service,
                        "desiredCount": asked,
                    }),
                    case,
                )
                .await;
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    (INVALID_PARAMETER, TASK_COUNT_NEGATIVE),
                    "case {case:?}: expected the modelled refusal of a count below its bound, \
                     got {code:?} with {message:?}"
                );
                let now = describe(&router, row).await;
                assert_eq!(
                    (
                        count(&now, "desiredCount", case),
                        count(&now, "runningCount", case),
                    ),
                    (row.created, row.created),
                    "case {case:?}: a refused update leaves the counts as they were, got {now}"
                );
                assert_eq!(
                    &running_tasks(&router, row).await,
                    held,
                    "case {case:?}: the very tasks it was running are the ones still running"
                );
            }
        }
    }

    // Where every row ARRIVES: the count it finally wants, running, with nothing pending.
    for row in ROWS {
        let wanted = row.wanted();
        converged(&router, row, wanted).await;
        let held = running_tasks(&router, row).await;
        assert_eq!(
            held.len() as i64,
            wanted,
            "case {:?}: the converged service holds one task per task it wants, got {held:?}",
            row.case
        );
    }

    // And the two series of each service: both are reading the count that service converged on,
    // and neither reads a count it never held — `DesiredTaskCount` nothing but the counts the
    // service was asked for (so the refused row's reads nothing but the count it kept), and
    // `RunningTaskCount` nothing above the largest of them, since it starts at none and climbs
    // one task at a time.
    for row in ROWS {
        let case = row.case;
        let wanted = row.wanted() as f64;
        let created = row.created as f64;
        let ceiling = created.max(wanted);

        let desired = series_settled(
            &router,
            row,
            DESIRED_TASK_COUNT,
            &format!("read {wanted}, the count the latest accepted update set"),
            |low, high| low == wanted || high == wanted,
        )
        .await;
        assert_reads_only(&desired, DESIRED_TASK_COUNT, &[created, wanted], case);

        let running = series_settled(
            &router,
            row,
            RUNNING_TASK_COUNT,
            &format!("bracket {wanted}, the count the service converged on"),
            |low, high| low <= wanted && wanted <= high,
        )
        .await;
        let counts: Vec<f64> = (0..=ceiling as i64).map(|count| count as f64).collect();
        assert_reads_only(&running, RUNNING_TASK_COUNT, &counts, case);
    }
}

/// How long a converged service is WATCHED below, re-read inside the loop that spends it: its
/// containers were given nothing but a wait far longer than this window, so a service whose
/// tasks stay up holds the very same tasks at the end of it however slowly the host got there.
const WATCH_WINDOW: Duration = Duration::from_secs(2);

/// RULE (the other half): the count a service converged on after an update STAYS converged, so
/// the series it publishes is a count that service really holds rather than one it passed
/// through.
#[tokio::test]
async fn an_updated_service_goes_on_holding_the_count_it_converged_on() {
    let router = emulator_with_cloudwatch_and_logs();
    // The two rows whose update MOVES the count in each direction; the scaling the other rows
    // check is the same work, and this case is about what happens AFTER it settles.
    let rows: Vec<&Row> = ROWS
        .iter()
        .filter(|row| matches!(row.update, Update::Accepted(wanted) if wanted != row.created))
        .collect();

    ok(
        &router,
        "CreateCluster",
        json!({
            "clusterName": CLUSTER,
            "settings": [{ "name": "containerInsights", "value": "enabled" }],
        }),
        "the cluster every row's service runs in",
    )
    .await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "command": STAYS_UP,
            }],
        }),
        "the revision every row's service runs",
    )
    .await;
    for row in &rows {
        ok(
            &router,
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": row.service,
                "taskDefinition": FAMILY,
                "desiredCount": row.created,
                "launchType": "FARGATE",
                "networkConfiguration": awsvpc_network_configuration(),
            }),
            row.case,
        )
        .await;
    }
    for row in &rows {
        converged(&router, row, row.created).await;
        if let Update::Accepted(wanted) = row.update {
            ok(
                &router,
                "UpdateService",
                json!({
                    "cluster": CLUSTER,
                    "service": row.service,
                    "desiredCount": wanted,
                }),
                row.case,
            )
            .await;
        }
    }

    let mut settled: Vec<(&Row, Vec<String>)> = Vec::new();
    for row in &rows {
        converged(&router, row, row.wanted()).await;
        settled.push((row, running_tasks(&router, row).await));
    }

    // Watched over a window, with the task set re-read inside it: what the assertion rests on
    // is the same tasks running read after read rather than a count caught between two
    // replacements.
    let until = Instant::now() + WATCH_WINDOW;
    while Instant::now() < until {
        ::tokio::time::sleep(POLL_INTERVAL).await;
        for (row, held) in &settled {
            let case = row.case;
            let service = describe(&router, row).await;
            assert_eq!(
                count(&service, "runningCount", case),
                row.wanted(),
                "case {case:?}: a converged service goes on holding its count, got {service}"
            );
            assert_eq!(
                &running_tasks(&router, row).await,
                held,
                "case {case:?}: the very tasks it converged on are the ones still running"
            );
        }
    }
}
