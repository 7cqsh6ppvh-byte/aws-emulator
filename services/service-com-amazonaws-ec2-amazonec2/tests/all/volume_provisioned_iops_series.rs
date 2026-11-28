// SPDX-License-Identifier: CC0-1.0

//! Which `AWS/EBS` series a volume publishes about the I/O performed on it, and which of them are
//! a PROVISIONED IOPS SSD volume's alone — driven over the wire the service speaks (`ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness), through the one seam a program of a
//! guest runs through (`run_in_instance_guest`, which is what the agent inside a guest delivers a
//! script to), and read back through Amazon CloudWatch's own `GetMetricStatistics`.
//!
//! THE RULE: the series a volume publishes are exactly the metrics Amazon EBS documents for one
//! volume, each dimensioned on `[VolumeId]`, carrying that metric's own documented unit, and
//! published only for the volume types its own documentation restricts it to. Two of them are so
//! restricted — `VolumeConsumedReadWriteOps` ("this metric is only available for Provisioned IOPS
//! SSD volumes") and `VolumeThroughputPercentage` ("used with Provisioned IOPS SSD volumes only"),
//! both from the Amazon EBS User Guide's "Amazon EBS metrics" catalog — so a volume of a
//! Provisioned IOPS SSD type carries both and a volume of every other type carries neither,
//! however much I/O it took. `VolumeThroughputPercentage` is "the percentage of I/O operations per
//! second (IOPS) delivered of the total IOPS provisioned", whose own documentation gives the
//! reading for a transfer nothing was queued behind: "if there are no other pending I/O requests
//! in a minute, the metric value will be 100 percent".
//!
//! The rows differ along what the rule generalises over: the volume TYPE — the two Provisioned
//! IOPS SSD types and, beside them, a general-purpose SSD type and a throughput-optimised HDD
//! type, which is reported on a cadence of its own — in the sizes each type admits.
//!
//! Every expected name, unit and figure is spelled out here rather than imported, so a wrong
//! constant in the implementation cannot make a case pass. Nothing here reads the metric store
//! directly: Amazon CloudWatch is mounted BESIDE Amazon EC2 on one engine, exactly as the
//! assembled router mounts them.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::element;
use super::instance_metric_publication::{cloudwatch_ok, ec2_ok, emulator, p};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The instance type the case launches: one built on the Nitro System, whose volumes the guest's
/// kernel presents as NVMe devices.
const NITRO_INSTANCE_TYPE: &str = "m5.large";

/// The image the launch names.
const AMI: &str = "ami-0123456789abcdef0";

/// The namespace a volume's own series are published under, and the one dimension they carry.
const NAMESPACE: &str = "AWS/EBS";
const VOLUME_ID_DIMENSION: &str = "VolumeId";

/// The stable link the kernel publishes for an EBS volume on a Nitro instance.
const BY_ID_LINK: &str = "/dev/disk/by-id/nvme-Amazon_Elastic_Block_Store_";

/// How long the polls below keep asking before giving up: far above the span any move they wait
/// for is owed in, so a loaded host is not what decides a case.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How often they look again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The window the datapoints are read over, either side of the instant the I/O happened, and the
/// period they are read at.
const READ_WINDOW_SECS: i64 = 900;
const READ_PERIOD_SECS: i64 = 60;

/// The block the copies move their bytes in, and how many of those blocks they move: one whole I/O
/// operation's worth, which is the smallest transfer every series below is a measurement of.
const BLOCK_BYTES: usize = 64 * 1024;
const BLOCKS: usize = 4;

/// The markers the guest's program reports its values under.
const DEVICE_MARKER: &str = "EBS-DEV";
const STATUS_MARKER: &str = "EBS-RC";
const BYTES_MARKER: &str = "EBS-BYTES";

/// The series EVERY volume publishes about the I/O performed on it, with the unit of each.
const ALWAYS_PUBLISHED: &[(&str, &str)] = &[
    ("VolumeReadOps", "Count"),
    ("VolumeWriteOps", "Count"),
    ("VolumeReadBytes", "Bytes"),
    ("VolumeWriteBytes", "Bytes"),
];

/// The two series a Provisioned IOPS SSD volume publishes ALONE, with the unit of each and the
/// reading each carries for the one read and the one write the program below performs.
const PROVISIONED_IOPS_ONLY: &[(&str, &str, f64)] = &[
    // The read and the write together, each one whole operation of the documented size.
    ("VolumeConsumedReadWriteOps", "Count", 2.0),
    // The reading for a transfer nothing was queued behind.
    ("VolumeThroughputPercentage", "Percent", 100.0),
];

/// One row: a volume to create, attach and perform I/O through.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The `VolumeType` it is created with.
    volume_type: &'static str,
    /// The `Iops` it is created with, for a type that provisions them.
    iops: Option<&'static str>,
    /// Its size in GiB, inside the range its type admits.
    size_gib: &'static str,
    /// The device the attachment asks for.
    device: &'static str,
    /// Whether Amazon EBS publishes [`PROVISIONED_IOPS_ONLY`] for this volume type.
    provisioned_iops: bool,
}

/// The rows: both Provisioned IOPS SSD types, and two types that are not — one general-purpose SSD
/// and one throughput-optimised HDD, whose smallest admitted size is far larger.
const ROWS: &[Row] = &[
    Row {
        case: "an io1 volume",
        volume_type: "io1",
        iops: Some("150"),
        size_gib: "4",
        device: "/dev/sdf",
        provisioned_iops: true,
    },
    Row {
        case: "an io2 volume",
        volume_type: "io2",
        iops: Some("300"),
        size_gib: "8",
        device: "/dev/sdg",
        provisioned_iops: true,
    },
    Row {
        case: "a gp3 volume",
        volume_type: "gp3",
        iops: None,
        size_gib: "2",
        device: "/dev/sdh",
        provisioned_iops: false,
    },
    Row {
        case: "an st1 volume",
        volume_type: "st1",
        iops: None,
        size_gib: "125",
        device: "/dev/sdi",
        provisioned_iops: false,
    },
];

/// The serial the device carrying `volume_id` presents: the volume id without its `-`.
fn serial_of(volume_id: &str) -> String {
    volume_id.replace('-', "")
}

/// The value the guest wrote under `marker`, or `None` when it wrote the marker with nothing after
/// it.
fn marker(written: &[String], marker: &str) -> Option<String> {
    written
        .iter()
        .filter_map(|line| line.strip_prefix(&format!("{marker} ")))
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
}

/// Launch one Nitro instance and answer its id.
async fn launch(router: &MultiServiceRouter, case: &str) -> String {
    let body = ec2_ok(
        router,
        case,
        "RunInstances",
        &[
            p("ImageId", AMI),
            p("InstanceType", NITRO_INSTANCE_TYPE),
            p("MinCount", "1"),
            p("MaxCount", "1"),
        ],
    )
    .await;
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must report an instance: {body}"))
}

/// The Availability Zone the control plane placed `instance_id` in.
async fn zone_of(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let body = ec2_ok(
        router,
        case,
        "DescribeInstances",
        &[p("InstanceId.1", instance_id)],
    )
    .await;
    element(&body, "availabilityZone")
        .unwrap_or_else(|| panic!("case {case:?}: the instance must report its zone: {body}"))
}

/// Look again until `DescribeVolumes` reports the attachment of `volume_id` as `attached`.
async fn until_attached(router: &MultiServiceRouter, case: &str, volume_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = ec2_ok(
            router,
            case,
            "DescribeVolumes",
            &[p("VolumeId.1", volume_id)],
        )
        .await;
        if super::ec2_query::elements(&body, "status")
            .iter()
            .any(|state| state == "attached")
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the attachment of {volume_id} never reached `attached`: {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create the volume `row` describes in `zone` and attach it to `instance_id`, answering its id —
/// waiting for the CONDITION a device the guest can see rests on, which is the attachment the
/// control plane reports.
async fn attached_volume(
    router: &MultiServiceRouter,
    row: &Row,
    zone: &str,
    instance_id: &str,
) -> String {
    let case = row.case;
    let mut params = vec![
        p("AvailabilityZone", zone),
        p("Size", row.size_gib),
        p("VolumeType", row.volume_type),
    ];
    if let Some(iops) = row.iops {
        params.push(p("Iops", iops));
    }
    let body = ec2_ok(router, case, "CreateVolume", &params).await;
    let volume_id = element(&body, "volumeId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVolume must report a volume: {body}"));
    // A volume reaches `available` a transition span after its create, so the attach is asked for
    // again until it is taken rather than after a wait of this suite's own choosing.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = super::ec2_query::call(
            router,
            REGION,
            "AttachVolume",
            &[
                p("VolumeId", &volume_id),
                p("InstanceId", instance_id),
                p("Device", row.device),
            ],
        )
        .await;
        if status == 200 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: AttachVolume never succeeded for {volume_id}, last answer {status}: \
             {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    until_attached(router, case, &volume_id).await;
    volume_id
}

/// Look again until the guest of `instance_id` can run a program at all.
async fn until_the_guest_is_up(engine: &engine::InMemoryEngine, case: &str, instance_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let up = {
            let state = ec2::state::service_state(engine).expect("the EC2 store");
            let mut store = state.lock();
            store.materialize_due_transitions();
            store.instance_guest_is_up(instance_id)
        };
        if up {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest of {instance_id} never came up"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run `script` in that instance's guest and answer the lines it wrote.
fn in_guest(
    engine: &engine::InMemoryEngine,
    case: &str,
    instance_id: &str,
    script: &str,
) -> Vec<String> {
    let state = ec2::state::service_state(engine).expect("the EC2 store");
    let mut store = state.lock();
    let run = store
        .run_in_instance_guest(instance_id, &[script.to_string()])
        .unwrap_or_else(|| panic!("case {case:?}: the guest of {instance_id} must run a program"));
    assert_eq!(
        run.status, 0,
        "case {case:?}: expected the script to run, got status {} with errors {:?} and output \
         {:?}",
        run.status, run.errors, run.output
    );
    run.output
}

/// The program the guest performs: resolve the device behind the volume's own link, write one
/// operation's worth of bytes through it and read the same range back, so the volume took I/O in
/// both directions.
fn block_io_program(volume_id: &str) -> String {
    let link = format!("{BY_ID_LINK}{}", serial_of(volume_id));
    format!(
        "set -u\n\
         DEV=$(readlink -f {link})\n\
         echo \"{DEVICE_MARKER} $DEV\"\n\
         REPORT=$(dd if=/dev/urandom of=$DEV bs={BLOCK_BYTES} count={BLOCKS} oflag=direct \
         conv=fsync 2>&1)\n\
         echo \"{STATUS_MARKER} $?\"\n\
         echo \"{BYTES_MARKER} $(echo \"$REPORT\" | tail -1 | cut -d' ' -f1)\"\n\
         dd if=$DEV bs={BLOCK_BYTES} count={BLOCKS} status=none > /dev/null\n"
    )
}

/// The datapoints of `metric` for `volume_id` around the instant the I/O happened, as
/// `(sum, maximum, unit)` per datapoint — empty when the series carries none.
async fn volume_datapoints(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    metric: &str,
) -> Vec<(f64, f64, String)> {
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or_default();
    let answer = cloudwatch_ok(
        router,
        case,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": metric,
            "Dimensions": [{"Name": VOLUME_ID_DIMENSION, "Value": volume_id}],
            "StartTime": now - READ_WINDOW_SECS,
            "EndTime": now + READ_WINDOW_SECS,
            "Period": READ_PERIOD_SECS,
            "Statistics": ["Sum", "Maximum"],
        }),
    )
    .await;
    answer["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| {
            (
                point["Sum"].as_f64().unwrap_or_default(),
                point["Maximum"].as_f64().unwrap_or_default(),
                point["Unit"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Look again until `metric` carries a datapoint for `volume_id` measuring at least `at_least`,
/// and answer the datapoints that measured anything: the datapoints are published off the answer
/// to a request, so they are asked for again rather than waited for.
async fn until_published(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    metric: &str,
    at_least: f64,
) -> Vec<(f64, f64, String)> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let points = volume_datapoints(router, case, volume_id, metric).await;
        let measured: Vec<(f64, f64, String)> = points
            .iter()
            .filter(|(sum, _, _)| *sum > 0.0)
            .cloned()
            .collect();
        if measured.iter().any(|(_, maximum, _)| *maximum >= at_least) {
            return measured;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {metric} of {volume_id} to carry a datapoint measuring at \
             least {at_least}, got {points:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE, over the table.
#[tokio::test]
async fn the_provisioned_iops_series_are_published_for_those_volume_types_alone() {
    let (router, engine) = emulator();
    let case = "a Nitro instance with volumes of several types attached";
    let instance_id = launch(&router, case).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;
    let zone = zone_of(&router, case, &instance_id).await;

    for row in ROWS {
        let case = row.case;
        let volume_id = attached_volume(&router, row, &zone, &instance_id).await;
        let written = in_guest(&engine, case, &instance_id, &block_io_program(&volume_id));

        // The I/O really happened: the link resolved to the device carrying this volume and the
        // copy through it moved the bytes it asked for.
        let device = marker(&written, DEVICE_MARKER).unwrap_or_default();
        assert!(
            device.starts_with("/dev/nvme"),
            "case {case:?}: expected the link to resolve to the NVMe device carrying {volume_id}, \
             got {device:?} of {written:?}"
        );
        assert_eq!(
            marker(&written, STATUS_MARKER).as_deref(),
            Some("0"),
            "case {case:?}: expected the copy through the device to succeed, got {written:?}"
        );
        let moved = BLOCKS * BLOCK_BYTES;
        assert_eq!(
            marker(&written, BYTES_MARKER).as_deref(),
            Some(moved.to_string().as_str()),
            "case {case:?}: expected the copy to report the {moved} bytes it moved, got \
             {written:?}"
        );

        // Every volume publishes the four series every volume publishes, in the documented unit.
        for (metric, unit) in ALWAYS_PUBLISHED {
            let points = until_published(&router, case, &volume_id, metric, 1.0).await;
            assert!(
                points.iter().all(|(_, _, carried)| carried == unit),
                "case {case:?}: expected {metric} of {volume_id} in {unit}, got {points:?}"
            );
        }

        // ... and the two restricted series only where the volume's own type is one Amazon EBS
        // publishes them for.
        for (metric, unit, reading) in PROVISIONED_IOPS_ONLY {
            if row.provisioned_iops {
                let measured = until_published(&router, case, &volume_id, metric, *reading).await;
                assert!(
                    measured
                        .iter()
                        .all(|(_, maximum, _)| (maximum - reading).abs() < f64::EPSILON),
                    "case {case:?}: expected every {metric} reading of {volume_id} to be \
                     {reading}, got {measured:?}"
                );
                assert!(
                    measured.iter().all(|(_, _, carried)| carried == unit),
                    "case {case:?}: expected {metric} of {volume_id} in {unit}, got {measured:?}"
                );
            } else {
                let points = volume_datapoints(&router, case, &volume_id, metric).await;
                assert!(
                    points.is_empty(),
                    "case {case:?}: a {volume_type} volume publishes no {metric} series at all, \
                     got {points:?} for {volume_id}",
                    volume_type = row.volume_type
                );
            }
        }
    }
}
