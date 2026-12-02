// SPDX-License-Identifier: CC0-1.0

//! The `AWS/ECS` RESERVATION series a cluster publishes for the capacity its container
//! instances registered, and the dimension set it is published on.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A cluster that holds registered container instances is measured by Amazon ECS and
//! > publishes, on the `ClusterName` dimension ALONE, the percentage of the CPU units and of
//! > the MiB of memory those instances registered that the tasks PLACED on them reserve — the
//! > metrics `CPUReservation` and `MemoryReservation`, each in the unit `Percent`. A task the
//! > cluster has not placed on one of its own container instances reserves none of that
//! > capacity and raises neither series, and a resource no registration of the cluster
//! > reported an amount for has no percentage at all, so that series is not published for it.
//!
//! `ContainerInstance$registeredResources` is "the amount of each resource that was available
//! on the container instance when the container agent registered it" and
//! `$remainingResources` is "the remaining CPU and memory that wasn't already allocated to
//! tasks", so the two halves of each ratio are exactly what `DescribeContainerInstances`
//! reports — which is what this suite checks the published percentage against, rather than
//! only against a number written here. `Cluster$registeredContainerInstancesCount` is what
//! decides which instances count ("this includes container instances in both `ACTIVE` and
//! `DRAINING` status"), and the two resource names are `Resource$name`'s own ("the name of the
//! resource, such as `CPU`, `MEMORY`, `PORTS`, `PORTS_UDP`, or a user-defined resource").
//!
//! The rows span what the rule generalises over: HOW MUCH the cluster's instances registered,
//! HOW MANY of them it holds (one and two, so the denominator is the cluster's and not one
//! host's), HOW MANY tasks are placed and how big they are (none, one, two), WHERE a task is
//! placed (a Fargate task, which runs on capacity AWS owns and so on no container instance of
//! the cluster, and a run the cluster cannot place at all, which takes none of its capacity),
//! and WHICH resources a registration reported an amount for (both, only the
//! CPU, and neither). A recording of a single 256/256 task on one registered instance is ONE
//! row of it.
//!
//! Nothing here reaches into a state struct: the clusters, the registrations, the revisions and
//! the tasks go through the ECS front door, the capacity is read back through
//! `DescribeContainerInstances`, and the series through CloudWatch's OWN `GetMetricStatistics`
//! and `ListMetrics` — the same store a client's `PutMetricData` writes into.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cloudwatch, create_cluster, emulator_with_cloudwatch_and_logs,
    identity_document, identity_document_signature, list, ok, string, POLL_INTERVAL,
};

/// The namespace a cluster's reservation is published in, and the two metric names it carries —
/// spelled out here rather than imported, so a wrong constant in the implementation cannot make
/// this suite pass.
const NAMESPACE: &str = "AWS/ECS";
const CPU_RESERVATION: &str = "CPUReservation";
const MEMORY_RESERVATION: &str = "MemoryReservation";

/// The one dimension such a series carries: the cluster it measures.
const CLUSTER_DIMENSION: &str = "ClusterName";

/// The unit a percentage is published in (`StandardUnit`'s `Percent`).
const PERCENT: &str = "Percent";

/// The period the series is read at: the cadence Amazon ECS reports a cluster reservation at,
/// and the finest period an alarm over a regular-resolution metric can be evaluated at.
const PERIOD_SECONDS: i64 = 60;

/// How close a published percentage has to be to the quotient it reports, in percentage points.
const TOLERANCE: f64 = 0.05;

/// The image every container of this suite names.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The program every container of this suite runs: it only WAITS, so a task stays placed for as
/// long as the suite reads the series it raises.
const PROGRAM: &str = "sleep 1700";

/// The ports the agent holds for itself, which every registration of this suite reports beside
/// the amounts — `PortMapping$hostPort`: "the default reserved ports are 22 for SSH, the Docker
/// ports 2375 and 2376, and the Amazon ECS container agent ports 51678-51680".
const AGENT_PORTS: [&str; 6] = ["22", "2375", "2376", "51678", "51679", "51680"];

/// How many further looks a check that expects NO datapoint takes. Together with
/// [`POLL_INTERVAL`] a window far longer than the spacing of a published series, so an
/// emptiness this suite asserts is one that HELD rather than one read too early.
const QUIET_LOOKS: usize = 20;

/// How long a wait for a published reading keeps looking. Generous: a series reports one WHOLE
/// minute at a time and takes the reading when that minute closes, so a reading this suite waits
/// for can be one minute away — and every wait stops the instant its own condition holds, so the
/// deadline only turns a failure into a failure rather than a hang.
const READING_BUDGET: std::time::Duration = std::time::Duration::from_secs(150);

/// One container instance a row registers: the machine it is of, and the amounts its
/// registration reports — `None` for a resource it reports no figure for at all.
struct Instance {
    ec2_instance_id: &'static str,
    cpu_units: Option<i64>,
    memory_mib: Option<i64>,
}

/// One run a row makes: how big each task is, how many of them, whether they go on Fargate
/// (capacity AWS owns) rather than on the cluster's own container instances, and whether the
/// cluster can PLACE them at all.
struct Run {
    cpu_units: i64,
    memory_mib: i64,
    count: i64,
    fargate: bool,
    /// `false` for a run bigger than the capacity the cluster has left: no task of it is placed,
    /// so it takes none of that capacity and raises neither series.
    placed: bool,
}

/// One row: a cluster, the capacity registered into it, the tasks run on it, and the percentage
/// each of the two series must then read — `None` for a series that must not be published.
struct Row {
    case: &'static str,
    cluster: &'static str,
    instances: &'static [Instance],
    runs: &'static [Run],
    cpu_reservation: Option<f64>,
    memory_reservation: Option<f64>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one task of 256/256 on one instance offering 1024 units and 2048 MiB",
        cluster: "reservation-one-task",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000001",
            cpu_units: Some(1024),
            memory_mib: Some(2048),
        }],
        runs: &[Run {
            cpu_units: 256,
            memory_mib: 256,
            count: 1,
            fargate: false,
            placed: true,
        }],
        cpu_reservation: Some(25.0),
        memory_reservation: Some(12.5),
    },
    Row {
        case: "two tasks of 512/1024 on one instance offering 2048 units and 4096 MiB",
        cluster: "reservation-two-tasks",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000002",
            cpu_units: Some(2048),
            memory_mib: Some(4096),
        }],
        runs: &[Run {
            cpu_units: 512,
            memory_mib: 1024,
            count: 2,
            fargate: false,
            placed: true,
        }],
        cpu_reservation: Some(50.0),
        memory_reservation: Some(50.0),
    },
    Row {
        case: "registered capacity with nothing placed on it: none of it is reserved",
        cluster: "reservation-idle",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000003",
            cpu_units: Some(1024),
            memory_mib: Some(2048),
        }],
        runs: &[],
        cpu_reservation: Some(0.0),
        memory_reservation: Some(0.0),
    },
    Row {
        case: "two instances share the cluster's denominator, and a share that is no round \
               percentage",
        cluster: "reservation-two-instances",
        instances: &[
            Instance {
                ec2_instance_id: "i-0aa00000000000004",
                cpu_units: Some(1024),
                memory_mib: Some(2048),
            },
            Instance {
                ec2_instance_id: "i-0aa00000000000005",
                cpu_units: Some(2048),
                memory_mib: Some(4096),
            },
        ],
        runs: &[Run {
            cpu_units: 256,
            memory_mib: 768,
            count: 1,
            fargate: false,
            placed: true,
        }],
        // 256 of 3072 units, and 768 of 6144 MiB.
        cpu_reservation: Some(256.0 * 100.0 / 3072.0),
        memory_reservation: Some(768.0 * 100.0 / 6144.0),
    },
    Row {
        case: "a Fargate task runs on capacity AWS owns, so it reserves none of the cluster's",
        cluster: "reservation-fargate",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000006",
            cpu_units: Some(1024),
            memory_mib: Some(2048),
        }],
        runs: &[Run {
            cpu_units: 256,
            memory_mib: 512,
            count: 1,
            fargate: true,
            placed: true,
        }],
        cpu_reservation: Some(0.0),
        memory_reservation: Some(0.0),
    },
    Row {
        case: "a registration that reports the CPU and no memory figure: only the CPU series",
        cluster: "reservation-cpu-only",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000007",
            cpu_units: Some(1024),
            memory_mib: None,
        }],
        runs: &[Run {
            cpu_units: 256,
            memory_mib: 256,
            count: 1,
            fargate: false,
            placed: true,
        }],
        cpu_reservation: Some(25.0),
        memory_reservation: None,
    },
    Row {
        case: "a run the cluster cannot place takes none of its capacity",
        cluster: "reservation-unplaceable",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000009",
            cpu_units: Some(1024),
            memory_mib: Some(1024),
        }],
        runs: &[
            Run {
                cpu_units: 512,
                memory_mib: 512,
                count: 1,
                fargate: false,
                placed: true,
            },
            // Bigger than what the host has left, so no host of the cluster admits it: the task
            // is not placed and reserves none of the cluster's capacity.
            Run {
                cpu_units: 1024,
                memory_mib: 1024,
                count: 1,
                fargate: false,
                placed: false,
            },
        ],
        cpu_reservation: Some(50.0),
        memory_reservation: Some(50.0),
    },
    Row {
        case: "a registration that reports neither amount: neither series",
        cluster: "reservation-no-amounts",
        instances: &[Instance {
            ec2_instance_id: "i-0aa00000000000008",
            cpu_units: None,
            memory_mib: None,
        }],
        runs: &[Run {
            cpu_units: 256,
            memory_mib: 256,
            count: 1,
            fargate: false,
            placed: true,
        }],
        cpu_reservation: None,
        memory_reservation: None,
    },
];

/// The `totalResources` one registration reports: the amounts it has a figure for, and the
/// ports the agent holds for itself.
fn total_resources(instance: &Instance) -> Value {
    let mut resources: Vec<Value> = Vec::new();
    if let Some(cpu_units) = instance.cpu_units {
        resources.push(json!({ "name": "CPU", "type": "INTEGER", "integerValue": cpu_units }));
    }
    if let Some(memory_mib) = instance.memory_mib {
        resources.push(json!({ "name": "MEMORY", "type": "INTEGER", "integerValue": memory_mib }));
    }
    resources.push(json!({
        "name": "PORTS",
        "type": "STRINGSET",
        "stringSetValue": AGENT_PORTS,
    }));
    Value::Array(resources)
}

/// Create the cluster, register its capacity, register the revisions its runs need and run
/// them. Answers the container instance ARNs, in the order the row registered them.
async fn set_up(router: &MultiServiceRouter, row: &Row) -> Vec<String> {
    let case = row.case;
    create_cluster(router, row.cluster, case).await;
    let mut instance_arns = Vec::new();
    for instance in row.instances {
        let registered = ok(
            router,
            "RegisterContainerInstance",
            json!({
                "cluster": row.cluster,
                "instanceIdentityDocument": identity_document(instance.ec2_instance_id),
                "instanceIdentityDocumentSignature": identity_document_signature(),
                "totalResources": total_resources(instance),
            }),
            case,
        )
        .await;
        instance_arns.push(string(
            &registered["containerInstance"],
            "containerInstanceArn",
            case,
        ));
    }
    for (index, run) in row.runs.iter().enumerate() {
        let family = format!("{}-{index}", row.cluster);
        let mut container = json!({
            "name": "app",
            "image": IMAGE,
            "essential": true,
            "command": ["sh", "-c", PROGRAM],
        });
        let mut definition = json!({ "family": family.clone() });
        let mut request = json!({
            "cluster": row.cluster,
            "taskDefinition": family,
            "count": run.count,
        });
        if run.fargate {
            // A Fargate revision sizes the TASK and takes the `awsvpc` network mode; the task
            // is placed on capacity AWS owns, so it takes no container instance of the cluster.
            definition["requiresCompatibilities"] = json!(["FARGATE"]);
            definition["networkMode"] = json!("awsvpc");
            definition["cpu"] = json!(run.cpu_units.to_string());
            definition["memory"] = json!(run.memory_mib.to_string());
            request["launchType"] = json!("FARGATE");
            request["networkConfiguration"] = awsvpc_network_configuration();
        } else {
            definition["requiresCompatibilities"] = json!(["EC2"]);
            definition["networkMode"] = json!("bridge");
            container["cpu"] = json!(run.cpu_units);
            container["memory"] = json!(run.memory_mib);
            request["launchType"] = json!("EC2");
        }
        definition["containerDefinitions"] = json!([container]);
        ok(router, "RegisterTaskDefinition", definition, case).await;
        let run_body = ok(router, "RunTask", request, case).await;
        let placed = list(&run_body, "tasks", case).len();
        if run.placed {
            assert_eq!(
                list(&run_body, "failures", case),
                Vec::<Value>::new(),
                "case {case:?}: expected the run to be placed with no failure, got {run_body}"
            );
            assert_eq!(
                placed,
                usize::try_from(run.count).unwrap_or_default(),
                "case {case:?}: expected {} task(s) placed, got {run_body}",
                run.count
            );
        } else {
            // "If your cluster doesn't have any registered container instances with the
            // required CPU units available, the task fails": the run is answered with the
            // failure the placement earned and places nothing.
            assert_eq!(
                placed, 0,
                "case {case:?}: expected a run the cluster cannot place to place nothing, got \
                 {run_body}"
            );
            assert!(
                !list(&run_body, "failures", case).is_empty(),
                "case {case:?}: expected a run the cluster cannot place to report a failure, \
                 got {run_body}"
            );
        }
    }
    instance_arns
}

/// Every datapoint CloudWatch holds for one of the cluster's reservation series, as the
/// `Datapoints` array — over a window wide enough to carry the stamps a series opens with.
async fn datapoints(router: &MultiServiceRouter, cluster: &str, metric: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let body = cloudwatch(
        router,
        "GetMetricStatistics",
        json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [{ "Name": CLUSTER_DIMENSION, "Value": cluster }],
            "StartTime": now - 1800.0,
            "EndTime": now + 1800.0,
            "Period": PERIOD_SECONDS,
            "Statistics": ["Minimum", "Maximum", "Average", "SampleCount"],
        }),
    )
    .await;
    body["Datapoints"].clone()
}

/// The statistics of one datapoint, as `(Minimum, Maximum, Average)`.
fn statistics(point: &Value, case: &str, metric: &str) -> (f64, f64, f64) {
    let read = |statistic: &str| {
        point[statistic].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: expected a {statistic} for {metric}, got {point}")
        })
    };
    (read("Minimum"), read("Maximum"), read("Average"))
}

/// Whether any datapoint of `points` reports exactly `expected` in each of its statistics.
fn reports(points: &Value, expected: f64) -> bool {
    points
        .as_array()
        .into_iter()
        .flatten()
        .any(|point| {
            ["Minimum", "Maximum", "Average"].into_iter().all(|statistic| {
                point[statistic]
                    .as_f64()
                    .is_some_and(|value| (value - expected).abs() <= TOLERANCE)
            })
        })
}

/// What the cluster's registered container instances report they were given of `resource`, and
/// what they have LEFT of it — the two figures the published percentage is the quotient of,
/// read through `DescribeContainerInstances`.
async fn reported_capacity(
    router: &MultiServiceRouter,
    cluster: &str,
    instance_arns: &[String],
    resource: &str,
    case: &str,
) -> (Option<i64>, Option<i64>) {
    let described = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": instance_arns }),
        case,
    )
    .await;
    let mut registered: Option<i64> = None;
    let mut remaining: Option<i64> = None;
    for instance in list(&described, "containerInstances", case) {
        for (member, total) in [
            ("registeredResources", &mut registered),
            ("remainingResources", &mut remaining),
        ] {
            let amount = instance[member]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|held| held["name"].as_str() == Some(resource))
                .find_map(|held| held["integerValue"].as_i64());
            if let Some(amount) = amount {
                *total = Some(total.unwrap_or_default() + amount);
            }
        }
    }
    (registered, remaining)
}

/// Wait until one of the cluster's datapoints of `metric` reports `expected` in each of its
/// statistics, and answer every datapoint the series then holds.
///
/// The reading is the CLOCK's work — a minute's datapoint is taken when that minute closes — so
/// this waits for the CONDITION rather than for a span.
async fn settled_series(
    router: &MultiServiceRouter,
    cluster: &str,
    metric: &str,
    expected: f64,
    case: &str,
) -> Value {
    let deadline = std::time::Instant::now() + READING_BUDGET;
    loop {
        // A reporting read of the cluster's own tasks, which materialises the clock-owed work
        // of this store exactly as the clock pump does — so this wait does not depend on a
        // pump happening to be awake for other work.
        ok(router, "ListTasks", json!({ "cluster": cluster }), case).await;
        let points = datapoints(router, cluster, metric).await;
        if reports(&points, expected) {
            return points;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected a {metric} datapoint reading {expected}, got {points}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert that no datapoint of `metric` arrives for `cluster` for as long as this looks.
async fn stays_empty(router: &MultiServiceRouter, cluster: &str, metric: &str, case: &str) {
    for _ in 0..QUIET_LOOKS {
        ok(router, "ListTasks", json!({ "cluster": cluster }), case).await;
        let points = datapoints(router, cluster, metric).await;
        assert!(
            points.as_array().is_some_and(|points| points.is_empty()),
            "case {case:?}: expected no {metric} datapoint for a cluster whose registrations \
             report no amount of it, got {points}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a cluster holding registered container instances publishes, on the cluster dimension
/// alone, the percentage of what those instances registered that the tasks placed on them
/// reserve — and publishes no percentage of a resource no registration reported.
#[tokio::test]
async fn a_cluster_publishes_what_the_tasks_placed_on_its_capacity_reserve_of_it() {
    let router = emulator_with_cloudwatch_and_logs();
    // Every row is set up before any is read, so the clock-owed work of all of them falls due
    // at once rather than one row's budget after another's.
    let mut registered_instances: Vec<Vec<String>> = Vec::new();
    for row in ROWS {
        registered_instances.push(set_up(&router, row).await);
    }

    for (row, instance_arns) in ROWS.iter().zip(&registered_instances) {
        let case = row.case;
        for (metric, expected, resource) in [
            (CPU_RESERVATION, row.cpu_reservation, "CPU"),
            (MEMORY_RESERVATION, row.memory_reservation, "MEMORY"),
        ] {
            let Some(expected) = expected else {
                stays_empty(&router, row.cluster, metric, case).await;
                continue;
            };

            // The quotient the series reports is the one a client can read off the cluster's
            // own container instances: what they were given, less what they have left.
            let (registered, remaining) =
                reported_capacity(&router, row.cluster, instance_arns, resource, case).await;
            let registered = registered.unwrap_or_else(|| {
                panic!("case {case:?}: expected a registered {resource} for {}", row.cluster)
            });
            let remaining = remaining.unwrap_or_else(|| {
                panic!("case {case:?}: expected a remaining {resource} for {}", row.cluster)
            });
            let reported = (registered - remaining) as f64 * 100.0 / registered as f64;
            assert!(
                (reported - expected).abs() <= TOLERANCE,
                "case {case:?}: expected {resource} registered {registered} and remaining \
                 {remaining} to make {expected}, got {reported}"
            );

            // The datapoint carrying that percentage arrives — the series reports a whole
            // minute at a time, so this waits for the reading rather than for a span.
            let points = settled_series(&router, row.cluster, metric, expected, case).await;

            // ...and no minute of the series reports MORE than what is reserved: a task the
            // cluster placed on none of its instances, and one that is not placed at all,
            // reserve none of that capacity.
            for point in points.as_array().into_iter().flatten() {
                assert_eq!(
                    point["Unit"],
                    json!(PERCENT),
                    "case {case:?}: expected {metric} in {PERCENT}, got {point}"
                );
                assert!(
                    point["SampleCount"].as_f64().unwrap_or_default() >= 1.0,
                    "case {case:?}: expected {metric} to aggregate an observation, got {point}"
                );
                let (minimum, maximum, average) = statistics(point, case, metric);
                for (statistic, value) in
                    [("Minimum", minimum), ("Maximum", maximum), ("Average", average)]
                {
                    assert!(
                        value <= expected + TOLERANCE,
                        "case {case:?}: expected no {metric} minute above {expected}, got \
                         {statistic} {value} in {point}"
                    );
                    assert!(
                        value >= 0.0,
                        "case {case:?}: expected {metric} to be a percentage, got {statistic} \
                         {value} in {point}"
                    );
                }
            }
        }
    }
}

/// RULE (the discoverability side): the two reservation series are catalogued for the cluster
/// on the `ClusterName` dimension ALONE, which is the whole identity of a cluster-wide series.
#[tokio::test]
async fn the_reservation_series_are_catalogued_on_the_cluster_dimension_alone() {
    let router = emulator_with_cloudwatch_and_logs();
    // One row's cluster: the catalogue entry is about the dimension SET, which every row of the
    // table above shares, and that table already spans the readings.
    let row = &ROWS[0];
    let case = row.case;
    set_up(&router, row).await;
    let expected = row
        .cpu_reservation
        .expect("the first row publishes a CPU reservation");
    settled_series(&router, row.cluster, CPU_RESERVATION, expected, case).await;

    let listed = cloudwatch(
        &router,
        "ListMetrics",
        json!({
            "Namespace": NAMESPACE,
            "Dimensions": [{ "Name": CLUSTER_DIMENSION, "Value": row.cluster }],
        }),
    )
    .await;
    let metrics: Vec<Value> = listed["Metrics"].as_array().cloned().unwrap_or_default();
    for metric in [CPU_RESERVATION, MEMORY_RESERVATION] {
        let entry = metrics
            .iter()
            .find(|held| held["MetricName"].as_str() == Some(metric))
            .unwrap_or_else(|| panic!("case {case:?}: expected {metric} among {metrics:?}"));
        let dimensions: Vec<(String, String)> = entry["Dimensions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|dimension| {
                (
                    dimension["Name"].as_str().unwrap_or_default().to_string(),
                    dimension["Value"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            dimensions,
            vec![(CLUSTER_DIMENSION.to_string(), row.cluster.to_string())],
            "case {case:?}: expected {metric} dimensioned by the cluster alone, got {entry}"
        );
    }
}
