// SPDX-License-Identifier: CC0-1.0

//! How long a container OCCUPYING a container instance's capacity holds it, and what the
//! cluster's published reservation of that capacity reads while it does — driven end to end
//! over the shared wire harness in [`crate::ecs_wire`], with Amazon EC2, Amazon EC2 Auto
//! Scaling and CloudWatch mounted beside this service on one engine.
//!
//! # The rule under test
//!
//! > A container whose task is placed ON one of its cluster's registered container instances
//! > occupies that host's capacity for as long as it runs, and what a client reads such a
//! > container for is the SHARE of the host it holds: the host's own `remainingResources` and
//! > the percentage of its cluster's registered resources the tasks placed on it reserve, which
//! > Amazon ECS publishes once a minute and an alarm grades over whole closed minutes. So the
//! > wall clock this emulator lets one wait of its program spend is bounded in those PERIODS
//! > rather than in the seconds-long spans a container holding no host's capacity is read over:
//! > such a task is still holding its share of the host — and its cluster is still publishing
//! > that share — once the periods a client has to wait out to read one have closed.
//!
//! `ContainerInstance$remainingResources` is "the remaining CPU and memory that wasn't already
//! allocated to tasks and is therefore available for new tasks", and what a task allocates is
//! what it RESERVES, so the share the series publishes is the one
//! `DescribeContainerInstances` reports — which is what this suite checks the published
//! percentage against. POSIX states what a wait means for the program: "the `sleep` utility
//! shall suspend execution for at least the integral number of seconds specified by the `time`
//! operand", so the program has not ended — and neither has the container, nor the task's hold
//! on the host — while one of its waits is outstanding.
//!
//! The rows differ along what the rule generalises over: WHERE the host came from (one the
//! cluster's owner registered itself, and one Amazon ECS acquired through a capacity provider
//! whose managed scaling it runs), WHAT the host offers (two different registrations, so the
//! share is a different percentage in each), and the CONTRAST the rule is read against — a
//! container that holds no container instance's capacity at all (a Fargate task, placed on
//! capacity AWS owns), whose wait is held to the narrower span, and a wait short enough that
//! the ceiling is not what ends it.
//!
//! The spans are never written out here: each is the emulator's own published reading of the
//! seconds a program named ([`wait_ceiling`] for a container holding no host's capacity,
//! [`hosted_capacity_wait_ceiling`] for one holding a host's), so this suite asserts the
//! ORDER of the two rather than a number of seconds of its own.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::{
    hosted_capacity_wait_ceiling, wait_ceiling, CONTAINER_WORK_SPAN, PUBLISH_INTERVAL,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    auto_scaling, awsvpc_network_configuration, cloudwatch, create_cluster, ec2_form,
    emulator_with_ec2_and_cloudwatch, identity_document, identity_document_signature, list, ok,
    poll_until, string, POLL_INTERVAL, SIGNED_REGION,
};

/// The namespace a cluster's reservation is published in and the two metric names it carries,
/// spelled out here rather than imported so a wrong constant in the implementation cannot make
/// this suite pass.
const NAMESPACE: &str = "AWS/ECS";
const CPU_RESERVATION: &str = "CPUReservation";
const MEMORY_RESERVATION: &str = "MemoryReservation";

/// The one dimension such a series carries: the cluster it measures.
const CLUSTER_DIMENSION: &str = "ClusterName";

/// The period that series is read at, in seconds: the cadence Amazon ECS reports a cluster
/// reservation at.
const PERIOD_SECONDS: i64 = 60;

/// How close a published percentage has to be to the quotient it reports, in percentage points.
const TOLERANCE: f64 = 0.05;

/// The image every container of this suite names.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The AMI every machine of this suite boots. Well-formed, which is all a launch needs.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The machine type the capacity provider's group launches.
const INSTANCE_TYPE: &str = "t3.micro";

/// The seconds the long-lived workloads of this suite name — far longer than anything this
/// suite spends, so what ends such a container is a ceiling of this emulator's and never the
/// wait running out.
const LONG_WAIT_SECONDS: u64 = 1_700;

/// The seconds the brief workload names: shorter than three work spans, so its wait is spent in
/// full whatever ceiling applies and the program reaches its own end.
const BRIEF_WAIT_SECONDS: u64 = 6;

/// `Task$lastStatus` members this suite names.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The CPU units and MiB each task of this suite reserves — the task-level size its revision
/// states.
const TASK_CPU_UNITS: i64 = 256;
const TASK_MEMORY_MIB: i64 = 256;

/// The MiB the Fargate contrast of this suite states instead: Fargate takes only the task
/// sizes it publishes a configuration for ("No Fargate configuration exists for given values"),
/// and 512 MiB is the smallest one that goes with 256 CPU units. What that task reserves decides
/// nothing here — it is placed on capacity AWS owns, so it occupies no host of the cluster.
const FARGATE_MEMORY_MIB: i64 = 512;

/// How long every wait of this suite keeps looking. Generous: a reading it waits for is one the
/// clock publishes when a period closes, and every wait stops the instant its condition holds,
/// so the deadline only turns a failure into a failure rather than a hang.
const BUDGET: Duration = Duration::from_secs(150);

/// The ports the agent holds for itself, which a registration reports beside the amounts —
/// `PortMapping$hostPort`: "the default reserved ports are 22 for SSH, the Docker ports 2375 and
/// 2376, and the Amazon ECS container agent ports 51678-51680".
const AGENT_PORTS: [&str; 6] = ["22", "2375", "2376", "51678", "51679", "51680"];

/// The user data a machine is launched with: the documented shell line that appends the
/// container agent's `ECS_CLUSTER` assignment to its configuration file, base64 as a launch
/// carries it.
fn launched_into(cluster: &str) -> String {
    use base64::Engine as _;

    base64::engine::general_purpose::STANDARD.encode(format!(
        "#!/bin/bash\necho ECS_CLUSTER={cluster} >> /etc/ecs/ecs.config\n"
    ))
}

/// Register one revision that runs nothing but a wait of `seconds`, and answer its family.
///
/// The revision states the TASK-level size, which is what the task then reserves of its host,
/// and its container states the same amount, as a revision run on the cluster's own capacity
/// may.
async fn register_waiting_revision(
    router: &MultiServiceRouter,
    family: &str,
    seconds: u64,
    fargate: bool,
    case: &str,
) {
    let mut container = json!({
        "name": "app",
        "image": IMAGE,
        "essential": true,
        "command": ["sh", "-c", format!("sleep {seconds}")],
    });
    let mut definition = json!({
        "family": family,
        "cpu": TASK_CPU_UNITS.to_string(),
    });
    if fargate {
        definition["memory"] = json!(FARGATE_MEMORY_MIB.to_string());
        definition["requiresCompatibilities"] = json!(["FARGATE"]);
        definition["networkMode"] = json!("awsvpc");
    } else {
        definition["memory"] = json!(TASK_MEMORY_MIB.to_string());
        definition["requiresCompatibilities"] = json!(["EC2"]);
        definition["networkMode"] = json!("bridge");
        container["cpu"] = json!(TASK_CPU_UNITS);
        container["memory"] = json!(TASK_MEMORY_MIB);
    }
    definition["containerDefinitions"] = json!([container]);
    ok(router, "RegisterTaskDefinition", definition, case).await;
}

/// Register one container instance into `cluster` through the agent's own call, reporting
/// `cpu_units` and `memory_mib`, and answer its ARN.
async fn register_host(
    router: &MultiServiceRouter,
    cluster: &str,
    ec2_instance_id: &str,
    cpu_units: i64,
    memory_mib: i64,
    case: &str,
) -> String {
    let registered = ok(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": cluster,
            "instanceIdentityDocument": identity_document(ec2_instance_id),
            "instanceIdentityDocumentSignature": identity_document_signature(),
            "totalResources": [
                { "name": "CPU", "type": "INTEGER", "integerValue": cpu_units },
                { "name": "MEMORY", "type": "INTEGER", "integerValue": memory_mib },
                { "name": "PORTS", "type": "STRINGSET", "stringSetValue": AGENT_PORTS },
            ],
        }),
        case,
    )
    .await;
    string(
        &registered["containerInstance"],
        "containerInstanceArn",
        case,
    )
}

/// Wire a capacity provider over an Auto Scaling group of the account whose managed scaling
/// Amazon ECS runs, and associate it with `cluster`: the capacity such a provider acquires is
/// the host the row's task is placed on.
async fn managed_scaling_provider(
    router: &MultiServiceRouter,
    cluster: &str,
    group: &str,
    provider: &str,
    case: &str,
) {
    let template = format!("{group}-lt");
    ec2_form(
        router,
        "CreateLaunchTemplate",
        &[
            ("LaunchTemplateName", template.as_str()),
            ("LaunchTemplateData.ImageId", IMAGE_ID),
            ("LaunchTemplateData.InstanceType", INSTANCE_TYPE),
            ("LaunchTemplateData.UserData", &launched_into(cluster)),
        ],
        case,
    )
    .await;
    let zone = format!("{SIGNED_REGION}a");
    auto_scaling(
        router,
        "CreateAutoScalingGroup",
        &[
            ("AutoScalingGroupName", group),
            ("LaunchTemplate.LaunchTemplateName", template.as_str()),
            ("MinSize", "0"),
            ("MaxSize", "2"),
            ("DesiredCapacity", "0"),
            ("AvailabilityZones.member.1", zone.as_str()),
        ],
        case,
    )
    .await;
    ok(
        router,
        "CreateCapacityProvider",
        json!({
            "name": provider,
            "autoScalingGroupProvider": {
                "autoScalingGroupArn": group,
                "managedScaling": { "status": "ENABLED", "targetCapacity": 100 },
            },
        }),
        case,
    )
    .await;
    ok(
        router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": cluster,
            "capacityProviders": [provider],
            "defaultCapacityProviderStrategy": [],
        }),
        case,
    )
    .await;
}

/// One task, as `DescribeTasks` reports it.
async fn described_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    case: &str,
) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// That task once it has reached `wanted` — the status is the CLOCK's, so this waits for the
/// condition rather than for a span.
async fn settled_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    wanted: &str,
    case: &str,
) -> Value {
    poll_until(
        case,
        &format!("the task to reach {wanted}"),
        || described_task(router, cluster, task_arn, case),
        |task| task["lastStatus"] == json!(wanted),
    )
    .await
}

/// The container instances `cluster` reports, read through `ListContainerInstances` and then
/// `DescribeContainerInstances`.
async fn described_hosts(router: &MultiServiceRouter, cluster: &str, case: &str) -> Vec<Value> {
    let listed = ok(
        router,
        "ListContainerInstances",
        json!({ "cluster": cluster }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&listed, "containerInstanceArns", case)
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": arns }),
        case,
    )
    .await;
    list(&described, "containerInstances", case)
}

/// What one described host reports of `resource` in `member`, and `None` for a resource it
/// reports no amount of.
fn reported_amount(host: &Value, member: &str, resource: &str) -> Option<i64> {
    host[member]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|held| held["name"].as_str() == Some(resource))
        .find_map(|held| held["integerValue"].as_i64())
}

/// The percentage of `resource` the cluster's registered hosts report as ALLOCATED: what they
/// were given, less what they have left, over what they were given — the quotient the published
/// series reports, read through `DescribeContainerInstances` itself.
fn allocated_share(hosts: &[Value], resource: &str, case: &str) -> f64 {
    let mut registered = 0_i64;
    let mut remaining = 0_i64;
    for host in hosts {
        registered += reported_amount(host, "registeredResources", resource).unwrap_or_else(|| {
            panic!("case {case:?}: expected a registered {resource}, got {host}")
        });
        remaining += reported_amount(host, "remainingResources", resource).unwrap_or_else(|| {
            panic!("case {case:?}: expected a remaining {resource}, got {host}")
        });
    }
    assert!(
        registered > 0,
        "case {case:?}: expected the cluster to hold registered {resource}, got {hosts:?}"
    );
    (registered - remaining) as f64 * 100.0 / registered as f64
}

/// Every datapoint CloudWatch holds for one of a cluster's reservation series, over a window
/// wide enough to carry the stamps a series opens with.
async fn datapoints(router: &MultiServiceRouter, cluster: &str, metric: &str) -> Vec<Value> {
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
            "Statistics": ["Minimum", "Maximum", "Average"],
        }),
    )
    .await;
    body["Datapoints"].as_array().cloned().unwrap_or_default()
}

/// The start of the whole minute `at` falls in, in seconds since the epoch: the stamp a
/// datapoint reporting that minute carries.
fn minute_start(at: SystemTime) -> i64 {
    let seconds = at
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let period = PERIOD_SECONDS.max(1);
    seconds - seconds % period
}

/// One row of the table: a cluster whose capacity a task of this suite occupies, how the host
/// got there, and the task placed on it.
struct Hosted {
    case: &'static str,
    cluster: &'static str,
    /// The machine a hand-registered host reports, or `None` for the row whose host Amazon ECS
    /// acquires through a capacity provider.
    registered: Option<(&'static str, i64, i64)>,
    /// The Auto Scaling group and provider the row's capacity comes from, for the row that has
    /// one.
    acquired: Option<(&'static str, &'static str)>,
}

const HOSTED: &[Hosted] = &[
    Hosted {
        case: "a host the cluster's owner registered, offering 1024 units and 1024 MiB",
        cluster: "hostedholdregistered",
        registered: Some(("i-0bb00000000000001", 1024, 1024)),
        acquired: None,
    },
    Hosted {
        case: "the host Amazon ECS acquired through a managed-scaling capacity provider",
        cluster: "hostedholdacquired",
        registered: None,
        acquired: Some(("hosted-hold-asg", "hostedholdprovider")),
    },
];

/// RULE: a task placed on one of its cluster's container instances goes on holding that host's
/// capacity — and its cluster goes on publishing the share it holds — past the span a container
/// holding no host's capacity is given, which is what lets a client read one closed period of
/// that series at the value the task really holds.
#[tokio::test]
async fn a_task_holds_its_hosts_capacity_for_as_long_as_the_capacity_is_read_over() {
    let case = "the hosted-capacity table";
    let router = emulator_with_ec2_and_cloudwatch();
    let long_wait = Duration::from_secs(LONG_WAIT_SECONDS);

    // Every row's estate is built, and its task placed, before any of them is watched, so the
    // windows below overlap rather than run one after another.
    let mut placed: Vec<(&Hosted, String)> = Vec::new();
    for row in HOSTED {
        let row_case = row.case;
        create_cluster(&router, row.cluster, row_case).await;
        if let Some((ec2_instance_id, cpu_units, memory_mib)) = row.registered {
            register_host(
                &router,
                row.cluster,
                ec2_instance_id,
                cpu_units,
                memory_mib,
                row_case,
            )
            .await;
        }
        let mut request = json!({
            "cluster": row.cluster,
            "taskDefinition": row.cluster,
            "count": 1,
        });
        if let Some((group, provider)) = row.acquired {
            managed_scaling_provider(&router, row.cluster, group, provider, row_case).await;
            request["capacityProviderStrategy"] =
                json!([{ "capacityProvider": provider, "weight": 1 }]);
        } else {
            request["launchType"] = json!("EC2");
        }
        register_waiting_revision(&router, row.cluster, LONG_WAIT_SECONDS, false, row_case).await;
        let run = ok(&router, "RunTask", request, row_case).await;
        let task = list(&run, "tasks", row_case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {row_case:?}: expected one task, got {run}"));
        placed.push((row, string(&task, "taskArn", row_case)));
    }

    // The CONTRAST the rule is read against: the same program on capacity AWS owns, which is no
    // container instance of the cluster, so nothing of a host is occupied and the wait is held
    // to the narrower span.
    let fargate_cluster = "hostedholdfargate";
    create_cluster(&router, fargate_cluster, case).await;
    register_waiting_revision(&router, fargate_cluster, LONG_WAIT_SECONDS, true, case).await;
    let fargate_run = ok(
        &router,
        "RunTask",
        json!({
            "cluster": fargate_cluster,
            "taskDefinition": fargate_cluster,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let fargate_task = string(
        &list(&fargate_run, "tasks", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected one Fargate task, got {fargate_run}")),
        "taskArn",
        case,
    );

    // ...and a wait BRIEF enough to be spent in full on a host, which shows the hosted reading
    // is a ceiling and not an exemption: that program reaches its own end, so its task stops.
    let brief_cluster = "hostedholdbrief";
    create_cluster(&router, brief_cluster, case).await;
    register_host(&router, brief_cluster, "i-0bb00000000000002", 1024, 1024, case).await;
    register_waiting_revision(&router, brief_cluster, BRIEF_WAIT_SECONDS, false, case).await;
    let brief_run = ok(
        &router,
        "RunTask",
        json!({
            "cluster": brief_cluster,
            "taskDefinition": brief_cluster,
            "count": 1,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
    let brief_task = string(
        &list(&brief_run, "tasks", case)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: expected one brief task, got {brief_run}")),
        "taskArn",
        case,
    );

    // Each hosted task is RUNNING on a host of its own cluster: the placement is the clock's, and
    // for the acquired row the capacity has to be launched and registered first.
    let mut hosts_of: BTreeMap<&str, String> = BTreeMap::new();
    let mut from_minute = i64::MAX;
    for (row, task_arn) in &placed {
        let row_case = row.case;
        let task = settled_task(&router, row.cluster, task_arn, RUNNING, row_case).await;
        let host = string(&task, "containerInstanceArn", row_case);
        from_minute = from_minute.min(minute_start(SystemTime::now()));
        hosts_of.insert(row.cluster, host);
    }

    // THE WINDOW: longer than the span a container holding no host's capacity is given for the
    // same wait, so a hosted container still running at the end of it is one held to the wider
    // reading rather than to that one. Both spans are the emulator's own published readings.
    let unhosted_span = wait_ceiling(long_wait);
    assert!(
        hosted_capacity_wait_ceiling(long_wait) > unhosted_span + PUBLISH_INTERVAL,
        "case {case:?}: expected a host's capacity to be held for more than one published \
         period past the span a container holding none is given, got {:?} against {unhosted_span:?}",
        hosted_capacity_wait_ceiling(long_wait)
    );
    let window = unhosted_span + CONTAINER_WORK_SPAN * 2;

    let watched_from = Instant::now();
    let deadline = watched_from + BUDGET;
    let mut series: BTreeMap<(&str, &str), Vec<Value>> = BTreeMap::new();
    loop {
        // Every hosted task is still RUNNING, still on the host it was placed on, and the host
        // still reports its share as allocated.
        for (row, task_arn) in &placed {
            let row_case = row.case;
            let task = described_task(&router, row.cluster, task_arn, row_case).await;
            assert_eq!(
                (
                    task["lastStatus"].clone(),
                    task["containerInstanceArn"].clone()
                ),
                (
                    json!(RUNNING),
                    json!(hosts_of.get(row.cluster).cloned().unwrap_or_default())
                ),
                "case {row_case:?}: expected the task to go on running on the host it occupies, \
                 got {task}"
            );
            let hosts = described_hosts(&router, row.cluster, row_case).await;
            for (resource, reserved) in [("CPU", TASK_CPU_UNITS), ("MEMORY", TASK_MEMORY_MIB)] {
                let registered = hosts
                    .iter()
                    .filter_map(|host| reported_amount(host, "registeredResources", resource))
                    .sum::<i64>();
                let remaining = hosts
                    .iter()
                    .filter_map(|host| reported_amount(host, "remainingResources", resource))
                    .sum::<i64>();
                assert_eq!(
                    registered - remaining,
                    reserved,
                    "case {row_case:?}: expected the host to report {reserved} {resource} \
                     allocated to the task it hosts, got {registered} registered and \
                     {remaining} remaining"
                );
            }
            for metric in [CPU_RESERVATION, MEMORY_RESERVATION] {
                series.insert(
                    (row.cluster, metric),
                    datapoints(&router, row.cluster, metric).await,
                );
            }
        }
        let published = series
            .values()
            .all(|points| points.iter().any(|point| stamped_from(point, from_minute)));
        let fargate_stopped = described_task(&router, fargate_cluster, &fargate_task, case).await
            ["lastStatus"]
            == json!(STOPPED);
        if Instant::now() >= watched_from + window && published && fargate_stopped {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a closed period of each series at or after minute \
             {from_minute} and the Fargate task to stop, got {series:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // ...and every minute of each series from the one the task came up in onwards reports the
    // share the host itself reports as allocated — the reading the cluster publishes is the
    // quotient a client can read off its own container instances, never the idle cluster a
    // released host would report.
    for (row, _) in &placed {
        let row_case = row.case;
        let hosts = described_hosts(&router, row.cluster, row_case).await;
        for (metric, resource) in [(CPU_RESERVATION, "CPU"), (MEMORY_RESERVATION, "MEMORY")] {
            let expected = allocated_share(&hosts, resource, row_case);
            assert!(
                expected > TOLERANCE,
                "case {row_case:?}: expected the host to report a {resource} share held, got \
                 {expected}"
            );
            let points = series
                .get(&(row.cluster, metric))
                .cloned()
                .unwrap_or_default();
            let reported: Vec<&Value> = points
                .iter()
                .filter(|point| stamped_from(point, from_minute))
                .collect();
            assert!(
                !reported.is_empty(),
                "case {row_case:?}: expected a {metric} minute at or after {from_minute}, got \
                 {points:?}"
            );
            for point in reported {
                for statistic in ["Minimum", "Maximum", "Average"] {
                    let value = point[statistic].as_f64().unwrap_or_else(|| {
                        panic!("case {row_case:?}: expected a {statistic} for {metric}, got {point}")
                    });
                    assert!(
                        (value - expected).abs() <= TOLERANCE,
                        "case {row_case:?}: expected {metric} {statistic} {expected}, got \
                         {value} in {point}"
                    );
                }
            }
        }
    }

    // The brief wait is spent in full on its host, so that program reached its own end: the
    // hosted reading is a CEILING on how long a wait may spend, not a licence to run for ever.
    let ended = settled_task(&router, brief_cluster, &brief_task, STOPPED, case).await;
    assert_eq!(
        ended["containers"][0]["exitCode"],
        json!(0),
        "case {case:?}: expected the brief wait's program to end on its own status, got {ended}"
    );
}

/// Whether `point` is stamped at or after the minute `from_minute` begins.
fn stamped_from(point: &Value, from_minute: i64) -> bool {
    point["Timestamp"]
        .as_f64()
        .is_some_and(|stamp| stamp as i64 >= from_minute)
}

