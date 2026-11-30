// SPDX-License-Identifier: CC0-1.0

//! The PAIR of `AWS/EBS` series a Provisioned IOPS SSD volume publishes alone, for I/O a guest
//! performed on it and on a volume of another type IN THE SAME INSTANT — driven over the wire the
//! service speaks (`ec2Query`, through the crate's shared [`super::ec2_query`] harness), through
//! the one seam a program of a guest runs through (`run_in_instance_guest`, which is what the
//! agent inside a guest delivers a script to), and read back through Amazon CloudWatch's own
//! `GetMetricStatistics`.
//!
//! THE RULE: `VolumeConsumedReadWriteOps` and `VolumeThroughputPercentage` are a Provisioned IOPS
//! SSD volume's own pair — "this metric is only available for Provisioned IOPS SSD volumes" and
//! "used with Provisioned IOPS SSD volumes only" (Amazon EBS User Guide, "Amazon EBS metrics") —
//! so BOTH of them are published, in the metric's own unit and in the same one-minute bucket as
//! the generic series of the same I/O, for a volume of such a type, and NEITHER of them for a
//! volume of any other type, however much I/O it took. `VolumeConsumedReadWriteOps` is "the total
//! amount of read and write operations" consumed, counted at the documented operation size
//! ([`IO_OPERATION_BYTES`]); `VolumeThroughputPercentage` is "the percentage of I/O operations per
//! second (IOPS) delivered of the total IOPS provisioned", whose own documentation gives the
//! reading for a transfer nothing was queued behind: "if there are no other pending I/O requests
//! in a minute, the metric value will be 100 percent".
//!
//! The rows differ along what the rule generalises over: WHICH Provisioned IOPS SSD type performed
//! the I/O and which type its twin is (a general-purpose SSD type and a throughput-optimised HDD
//! type, whose publication cadence is one of its own), and the SIZE of the transfer — one that is
//! a whole number of documented operations and one that is not, so the counted operations differ
//! per row while the delivered percentage does not.
//!
//! Every expected name, unit and figure is spelled out here rather than imported, so a wrong
//! constant in the implementation cannot make a case pass. Nothing here reads the metric store
//! directly: Amazon CloudWatch is mounted BESIDE Amazon EC2 on one engine, exactly as the
//! assembled router mounts them.

use std::collections::BTreeSet;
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
const POLL_DEADLINE: Duration = Duration::from_secs(90);

/// How often they look again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The window the datapoints are read over, either side of the instant the I/O happened, and the
/// period they are read at — the one-minute bucket the series are published in.
const READ_WINDOW_SECS: i64 = 900;
const READ_PERIOD_SECS: i64 = 60;

/// How many bytes ONE consumed I/O operation moves at most: "I/O operations that are smaller than
/// 256 KiB each count as 1 consumed IOPS" (Amazon EBS User Guide, `VolumeConsumedReadWriteOps`).
const IO_OPERATION_BYTES: usize = 256 * 1024;

/// The block the copies move their bytes in.
const BLOCK_BYTES: usize = 64 * 1024;

/// The reading `VolumeThroughputPercentage` carries for a transfer nothing was queued behind.
const FULLY_DELIVERED_PERCENT: f64 = 100.0;

/// The generic series of the same write, with its unit: the series EVERY volume publishes, whose
/// bucket the restricted pair has to share.
const GENERIC_SERIES: (&str, &str) = ("VolumeWriteBytes", "Bytes");

/// The markers the guest's program reports its values under, per side.
const STATUS_MARKER: &str = "EBS-RC";
const BYTES_MARKER: &str = "EBS-BYTES";

/// The label each side of a row is written under, in the guest and in every assertion.
const PROVISIONED_LABEL: &str = "IOPS";
const TWIN_LABEL: &str = "TWIN";

/// One of the two series a Provisioned IOPS SSD volume publishes alone: its name, its unit, and
/// what one bucket of it reads for a transfer of `moved` bytes.
struct Pair {
    /// The `MetricName` the series is published under.
    metric: &'static str,
    /// The `StandardUnit` its datapoints carry.
    unit: &'static str,
    /// The reading the bucket of a transfer of that many bytes carries.
    reading: fn(usize) -> f64,
}

/// The pair, with the reading of each.
const PROVISIONED_IOPS_PAIR: &[Pair] = &[
    Pair {
        metric: "VolumeConsumedReadWriteOps",
        unit: "Count",
        // The operations the transfer took at the documented operation size.
        reading: |moved| as_f64(moved.div_ceil(IO_OPERATION_BYTES)),
    },
    Pair {
        metric: "VolumeThroughputPercentage",
        unit: "Percent",
        // Whatever was moved, nothing was queued behind it.
        reading: |_| FULLY_DELIVERED_PERCENT,
    },
];

/// One volume to create and attach.
struct Volume {
    /// The `VolumeType` it is created with.
    volume_type: &'static str,
    /// The `Iops` it is created with, for a type that provisions them.
    iops: Option<&'static str>,
    /// Its size in GiB, inside the range its type admits.
    size_gib: &'static str,
    /// The device the attachment asks for.
    device: &'static str,
}

/// One row: a Provisioned IOPS SSD volume, a twin of another type, and the transfer both take in
/// the same instant.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The volume whose type Amazon EBS publishes the pair for.
    provisioned: Volume,
    /// The volume of another type, written in the very same instant.
    twin: Volume,
    /// How many blocks of [`BLOCK_BYTES`] each side is written.
    blocks: usize,
}

/// The rows: each Provisioned IOPS SSD type beside a twin of a type that is not one, and transfers
/// of two different sizes.
const ROWS: &[Row] = &[
    Row {
        // 1 MiB: a whole number of documented operations.
        case: "an io2 volume beside a gp3 twin",
        provisioned: Volume {
            volume_type: "io2",
            iops: Some("300"),
            size_gib: "8",
            device: "/dev/sdf",
        },
        twin: Volume {
            volume_type: "gp3",
            iops: None,
            size_gib: "8",
            device: "/dev/sdg",
        },
        blocks: 16,
    },
    Row {
        // 320 KiB: one operation and a part of another, which counts as two.
        case: "an io1 volume beside an st1 twin",
        provisioned: Volume {
            volume_type: "io1",
            iops: Some("150"),
            size_gib: "4",
            device: "/dev/sdh",
        },
        twin: Volume {
            volume_type: "st1",
            iops: None,
            size_gib: "125",
            device: "/dev/sdi",
        },
        blocks: 5,
    },
];

/// `value` as the figure a datapoint is compared against.
fn as_f64(value: usize) -> f64 {
    f64::from(u32::try_from(value).expect("a figure this suite's transfers fit in"))
}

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

/// Create `volume` in `zone`, attach it to `instance_id` and answer its id — waiting for the
/// CONDITION a device the guest can see rests on, which is the attachment the control plane
/// reports.
async fn attached_volume(
    router: &MultiServiceRouter,
    case: &str,
    volume: &Volume,
    zone: &str,
    instance_id: &str,
) -> String {
    let mut params = vec![
        p("AvailabilityZone", zone),
        p("Size", volume.size_gib),
        p("VolumeType", volume.volume_type),
    ];
    if let Some(iops) = volume.iops {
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
                p("Device", volume.device),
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

/// The program the guest performs: for each `(label, volume id)` in turn, resolve the device
/// behind that volume's own link and write `blocks` blocks through it — ONE run, so both volumes
/// take their I/O in the same instant.
fn write_program(targets: &[(&str, &str)], blocks: usize) -> String {
    let mut script = String::from("set -u\n");
    for (label, volume_id) in targets {
        let link = format!("{BY_ID_LINK}{}", serial_of(volume_id));
        script.push_str(&format!(
            "DEV=$(readlink -f {link})\n\
             REPORT=$(dd if=/dev/urandom of=$DEV bs={BLOCK_BYTES} count={blocks} oflag=direct \
             conv=fsync 2>&1)\n\
             echo \"{STATUS_MARKER}-{label} $?\"\n\
             echo \"{BYTES_MARKER}-{label} $(echo \"$REPORT\" | tail -1 | cut -d' ' -f1)\"\n"
        ));
    }
    script
}

/// One datapoint as this suite asserts on it: the bucket it is stamped with, what it folded and
/// the unit it carries.
#[derive(Debug, Clone)]
struct Point {
    at: i64,
    sum: f64,
    maximum: f64,
    unit: String,
}

/// Every datapoint of `metric` for `volume_id` around the instant the I/O happened, read at
/// one-minute granularity so each published bucket is visible on its own.
async fn datapoints(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    metric: &str,
) -> Vec<Point> {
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
    let mut points: Vec<Point> = answer["Datapoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|point| Point {
            at: point["Timestamp"].as_f64().unwrap_or_default().round() as i64,
            sum: point["Sum"].as_f64().unwrap_or_default(),
            maximum: point["Maximum"].as_f64().unwrap_or_default(),
            unit: point["Unit"].as_str().unwrap_or_default().to_string(),
        })
        .collect();
    points.sort_by_key(|point| point.at);
    points
}

/// The datapoints that MEASURED something, which are the buckets the I/O fell in — an attached
/// volume also publishes a reading of zero for the periods nothing moved in.
fn measuring(points: &[Point]) -> Vec<Point> {
    points
        .iter()
        .filter(|point| point.maximum > 0.0)
        .cloned()
        .collect()
}

/// The buckets a set of datapoints is stamped with.
fn buckets(points: &[Point]) -> BTreeSet<i64> {
    points.iter().map(|point| point.at).collect()
}

/// Look again until `metric` of `volume_id` carries a datapoint measuring the I/O performed, and
/// answer those datapoints: they are published off the answer to a request, so they are asked for
/// again rather than waited for.
async fn until_measured(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    metric: &str,
) -> Vec<Point> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let points = datapoints(router, case, volume_id, metric).await;
        let measured = measuring(&points);
        if !measured.is_empty() {
            return measured;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {metric} of {volume_id} to carry a datapoint measuring the \
             I/O performed, got {points:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE, over the table.
#[tokio::test]
async fn both_provisioned_iops_series_are_published_for_the_write_of_the_same_instant() {
    let (router, engine) = emulator();
    let case = "a Nitro instance with a Provisioned IOPS volume and a twin attached";
    let instance_id = launch(&router, case).await;
    until_the_guest_is_up(&engine, case, &instance_id).await;
    let zone = zone_of(&router, case, &instance_id).await;

    for row in ROWS {
        let case = row.case;
        let provisioned =
            attached_volume(&router, case, &row.provisioned, &zone, &instance_id).await;
        let twin = attached_volume(&router, case, &row.twin, &zone, &instance_id).await;

        // ONE run writes both devices, so both volumes took their I/O in the same instant.
        let written = in_guest(
            &engine,
            case,
            &instance_id,
            &write_program(
                &[
                    (PROVISIONED_LABEL, &provisioned),
                    (TWIN_LABEL, &twin),
                ],
                row.blocks,
            ),
        );
        let moved = row.blocks * BLOCK_BYTES;
        for label in [PROVISIONED_LABEL, TWIN_LABEL] {
            let status = marker(&written, &format!("{STATUS_MARKER}-{label}"));
            assert_eq!(
                status.as_deref(),
                Some("0"),
                "case {case:?}: expected the write of the {label} side to succeed, got \
                 {status:?} of {written:?}"
            );
            let reported = marker(&written, &format!("{BYTES_MARKER}-{label}"));
            assert_eq!(
                reported.as_deref(),
                Some(moved.to_string().as_str()),
                "case {case:?}: expected the {label} side to report the {moved} bytes it moved, \
                 got {reported:?} of {written:?}"
            );
        }

        // The generic series of BOTH volumes reports that write, in the documented unit.
        let bytes = as_f64(moved);
        let (generic, generic_unit) = GENERIC_SERIES;
        let write_points = until_measured(&router, case, &provisioned, generic).await;
        let twin_write_points = until_measured(&router, case, &twin, generic).await;
        for (volume_id, points) in [
            (&provisioned, &write_points),
            (&twin, &twin_write_points),
        ] {
            let total: f64 = points.iter().map(|point| point.sum).sum();
            assert!(
                (total - bytes).abs() < f64::EPSILON,
                "case {case:?}: expected {generic} of {volume_id} to total {bytes}, got {points:?}"
            );
            assert!(
                points.iter().all(|point| point.unit == generic_unit),
                "case {case:?}: expected {generic} of {volume_id} in {generic_unit}, got \
                 {points:?}"
            );
        }
        let write_buckets = buckets(&write_points);

        // ... and the restricted PAIR is published for the Provisioned IOPS SSD volume — both
        // series, in the metric's own unit, in the very buckets the generic series of the same
        // I/O fell in — and not at all for the twin.
        for pair in PROVISIONED_IOPS_PAIR {
            let metric = pair.metric;
            let expected = (pair.reading)(moved);
            let measured = until_measured(&router, case, &provisioned, metric).await;
            let total: f64 = measured.iter().map(|point| point.sum).sum();
            assert!(
                (total - expected).abs() < f64::EPSILON,
                "case {case:?}: expected {metric} of {provisioned} to total {expected}, got \
                 {measured:?}"
            );
            assert!(
                measured.iter().all(|point| point.unit == pair.unit),
                "case {case:?}: expected {metric} of {provisioned} in {unit}, got {measured:?}",
                unit = pair.unit
            );
            let measured_buckets = buckets(&measured);
            assert_eq!(
                measured_buckets, write_buckets,
                "case {case:?}: expected {metric} of {provisioned} in the same bucket(s) as \
                 {generic}, {write_buckets:?}, got {measured_buckets:?}"
            );
            let twin_points = datapoints(&router, case, &twin, metric).await;
            assert!(
                twin_points.is_empty(),
                "case {case:?}: a {volume_type} volume publishes no {metric} series at all, got \
                 {twin_points:?} for {twin}",
                volume_type = row.twin.volume_type
            );
        }
    }
}
