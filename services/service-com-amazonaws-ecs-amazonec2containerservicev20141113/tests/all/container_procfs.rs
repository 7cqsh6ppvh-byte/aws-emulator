// SPDX-License-Identifier: CC0-1.0

//! The PROCFS a running container's program reads its own filesystems out of, driven end to
//! end through `RegisterTaskDefinition`, `RunTask` and the stream the `awslogs` driver
//! delivers to.
//!
//! RULE: a container of a `LINUX` task runs on a kernel that mounts a proc filesystem at
//! `/proc`, so a program inside it reads its own mount table and its own block devices from
//! there: "/proc/mounts ... is a list of all filesystems currently mounted" — one row per
//! mount, carrying what is mounted, where, its filesystem TYPE and the options it was mounted
//! with — and "/proc/partitions contains the major and minor numbers of each partition as well
//! as the number of 1024-byte blocks and the partition name" (`proc(5)`). The rows describe
//! THIS container: its own root filesystem, the proc filesystem itself, and one row per
//! `mountPoints[].containerPath` the task definition declares, each naming the storage that was
//! really attached there — for a volume the launch configured as a managed Amazon EBS volume,
//! the device it was attached as, the `filesystemType` the configuration asked for ("the
//! available filesystem types are `ext3`, `ext4`, and `xfs`. If no value is specified, the
//! `xfs` filesystem type is used by default") and the `sizeInGiB` it was created with, which is
//! the device's capacity in 1024-byte blocks; and `df` reports that filesystem's own space.
//!
//! Why it matters: software that discovers its own storage reads `/proc`, and a client that
//! puts a task's data on a volume has no other way to ask whether the volume it was told is
//! attached is really mounted, with the filesystem and the size it asked for.
//!
//! The rows differ along what the rule generalises over: the filesystem TYPE asked for (`ext4`,
//! `ext3`, none at all — which is the documented default), the SIZE of the volume (the smallest
//! Amazon EBS creates, a few gibibytes, the largest), whether the mount is `readOnly`, where it
//! is mounted, and the KIND of volume behind it (one the launch configures as a managed Amazon
//! EBS volume, and a `host` volume this emulator holds the files of itself, which is on no
//! device of its own).
//!
//! Nothing here reaches into a state struct: the cluster, the revisions and the launches go
//! through the ECS front door, the log group through CloudWatch Logs' own `CreateLogGroup`, and
//! every value asserted is read back out of the container's own output through `GetLogEvents`.
//! Every wait polls for its CONDITION until a generous deadline passes, so a loaded host looks
//! again instead of failing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cluster_with_capacity, list, ok, seed_awsvpc_subnets, string, SIGNED_REGION};

/// The cluster every launch below runs in.
const CLUSTER: &str = "procfs";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The image every container starts from: one this emulator ships no files of, so everything
/// the program reads is the container's own.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The log group every row delivers to, and the `awslogs-stream-prefix` its configuration
/// names — so its stream is `<prefix>/<container>/<task id>`.
const LOG_GROUP: &str = "/emulator/ecs/procfs";
const STREAM_PREFIX: &str = "guest";

/// The infrastructure role the volume configurations name —
/// `TaskManagedEBSVolumeConfiguration$roleArn`, "the ARN of the IAM role to associate with this
/// volume".
const INFRASTRUCTURE_ROLE: &str = "arn:aws:iam::000000000000:role/ecsInfrastructureRole";

/// What a writable row writes through its mount and reads back, which is what proves the mount
/// the table describes is the filesystem the program really works over.
const MARKER: &str = "written-through-the-mount";

/// The markers the program writes around each section of its output, so the rows of one file
/// are told from the rows of another whatever either holds.
const MOUNTS_BEGIN: &str = "BEGIN-MOUNTS";
const MOUNTS_END: &str = "END-MOUNTS";
const PARTITIONS_BEGIN: &str = "BEGIN-PARTITIONS";
const PARTITIONS_END: &str = "END-PARTITIONS";
const STORAGE_BEGIN: &str = "BEGIN-DF";
const STORAGE_END: &str = "END-DF";

/// The last line every program writes, which is what makes the lines before it the whole of
/// what it wrote.
const DONE: &str = "DONE";

/// How many 1024-byte blocks one gibibyte is, which is the unit `sizeInGiB` is stated in and
/// the unit `/proc/partitions` counts in. Spelled out here rather than imported, so a wrong
/// figure in the implementation cannot make a row pass.
const BLOCKS_PER_GIB: u64 = 1024 * 1024;

/// The filesystem a container's own ROOT is, which is what its row names in both its device and
/// its type column — the union mount a container runtime assembles.
const ROOT_FILESYSTEM: &str = "overlay";

/// How often a poll re-reads the emulator, and how long it keeps looking. The deadline is
/// generous on purpose: it is only here so output that never arrives fails the test instead of
/// hanging it, and nothing below asserts on how long anything took.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_BUDGET: Duration = Duration::from_secs(240);

/// The volume one row's launch configures as a managed Amazon EBS volume.
struct ManagedVolume {
    /// `TaskManagedEBSVolumeConfiguration$filesystemType`, as the launch wrote it — `None` for a
    /// launch that names none.
    filesystem_type: Option<&'static str>,
    /// The type the mount is then formatted with, which is the documented default for a launch
    /// that named none.
    formatted_as: &'static str,
    /// `TaskManagedEBSVolumeConfiguration$sizeInGiB`.
    size_gib: u64,
}

/// One row: a container with one mount point, and what its guest is to read about it.
struct Row {
    case: &'static str,
    /// `MountPoint$containerPath`.
    path: &'static str,
    /// `MountPoint$readOnly`.
    read_only: bool,
    /// The volume behind it, and `None` for a `host` volume — one this emulator holds the files
    /// of itself, which is on no device of its own.
    volume: Option<ManagedVolume>,
}

const ROWS: &[Row] = &[
    Row {
        case: "an ext4 volume of a few gibibytes, mounted read-write",
        path: "/data",
        read_only: false,
        volume: Some(ManagedVolume {
            filesystem_type: Some("ext4"),
            formatted_as: "ext4",
            size_gib: 4,
        }),
    },
    Row {
        // "If no value is specified, the `xfs` filesystem type is used by default."
        case: "a volume whose configuration names no filesystem type, mounted deeper",
        path: "/mnt/store",
        read_only: false,
        volume: Some(ManagedVolume {
            filesystem_type: None,
            formatted_as: "xfs",
            size_gib: 1,
        }),
    },
    Row {
        case: "an ext3 volume of the largest size, mounted read-only",
        path: "/archive",
        read_only: true,
        volume: Some(ManagedVolume {
            filesystem_type: Some("ext3"),
            formatted_as: "ext3",
            size_gib: 16_384,
        }),
    },
    Row {
        case: "a host volume, which is on no device of its own",
        path: "/scratch",
        read_only: false,
        volume: None,
    },
];

/// A router carrying Amazon ECS and CloudWatch Logs over ONE shared engine — the service a
/// container's output is delivered to — with the subnets an `awsvpc` placement names in the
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
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// One CloudWatch Logs call, the way a client makes it. Answered with the parsed body and the
/// status, because a stream nothing has been delivered to yet is answered a refusal a poll
/// treats as "nothing yet".
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{SIGNED_REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDECSTEST/20260101/{SIGNED_REGION}\
                 /logs/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// The program one row's container runs: it writes out the two files the kernel publishes, asks
/// for the space on the filesystem its mount point is on, and — where the mount is writable —
/// writes a file through it and reads it back.
fn program(row: &Row) -> String {
    let path = row.path;
    let mut program = format!(
        "echo {MOUNTS_BEGIN}; cat /proc/mounts; echo {MOUNTS_END}; \
         echo {PARTITIONS_BEGIN}; cat /proc/partitions; echo {PARTITIONS_END}; \
         echo GREP=$(grep ' {path} ' /proc/mounts); \
         echo {STORAGE_BEGIN}; df -k {path}; echo {STORAGE_END}; "
    );
    if !row.read_only {
        program.push_str(&format!(
            "echo {MARKER} > {path}/probe.txt; echo WROTE=$(cat {path}/probe.txt); "
        ));
    }
    program.push_str(&format!("echo {DONE}"));
    program
}

/// Register one revision of `family` for `row`: the volume it declares, the container that
/// mounts it at the row's `containerPath`, and the program above.
async fn register(router: &MultiServiceRouter, family: &str, row: &Row) {
    let volume = match row.volume {
        // "Whether the volume should be configured at launch time ... specify a
        // `volumeConfigurations` object when calling ... `RunTask`".
        Some(_) => json!({ "name": "vol", "configuredAtLaunch": true }),
        // An empty `host` volume, whose data belongs to the task.
        None => json!({ "name": "vol", "host": {} }),
    };
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "volumes": [volume],
            "runtimePlatform": { "operatingSystemFamily": "LINUX", "cpuArchitecture": "X86_64" },
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "memory": 128,
                "essential": true,
                "command": ["sh", "-c", program(row)],
                "mountPoints": [{
                    "sourceVolume": "vol",
                    "containerPath": row.path,
                    "readOnly": row.read_only,
                }],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": SIGNED_REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
        row.case,
    )
    .await;
}

/// `RunTask` one task of `family`, carrying the volume configuration `row` names, and answer its
/// ARN.
async fn run_task(router: &MultiServiceRouter, family: &str, row: &Row) -> String {
    let mut request = json!({ "cluster": CLUSTER, "taskDefinition": family });
    if let Some(volume) = &row.volume {
        let mut managed = json!({
            "roleArn": INFRASTRUCTURE_ROLE,
            "sizeInGiB": volume.size_gib,
            "volumeType": "gp3",
        });
        if let Some(filesystem_type) = volume.filesystem_type {
            managed["filesystemType"] = json!(filesystem_type);
        }
        request["volumeConfigurations"] =
            json!([{ "name": "vol", "managedEBSVolume": managed }]);
    }
    let body = ok(router, "RunTask", request, row.case).await;
    let tasks = list(&body, "tasks", row.case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {:?}: expected a task back, got {body}", row.case));
    string(task, "taskArn", row.case)
}

/// The lines the container of the task `arn` wrote, read again until the last of them has
/// arrived — waiting for the CONDITION, not for a span.
async fn written_lines(router: &MultiServiceRouter, arn: &str, case: &str) -> Vec<String> {
    let task_id = arn.rsplit('/').next().unwrap_or_default();
    let stream = format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}");
    let deadline = Instant::now() + POLL_BUDGET;
    loop {
        let (status, body) = logs(
            router,
            "GetLogEvents",
            json!({
                "logGroupName": LOG_GROUP,
                "logStreamName": stream,
                "startFromHead": true,
            }),
        )
        .await;
        let lines: Vec<String> = if status == 200 {
            body["events"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        } else {
            Vec::new()
        };
        if lines.iter().any(|line| line == DONE) {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the container's program to write {DONE} in {stream}, got \
             {lines:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The lines between `begin` and `end` in what the program wrote — one section of its output.
fn section(lines: &[String], begin: &str, end: &str, case: &str) -> Vec<String> {
    let from = lines
        .iter()
        .position(|line| line == begin)
        .unwrap_or_else(|| panic!("case {case:?}: expected the {begin} marker, got {lines:?}"));
    let to = lines
        .iter()
        .position(|line| line == end)
        .unwrap_or_else(|| panic!("case {case:?}: expected the {end} marker, got {lines:?}"));
    lines[from + 1..to].to_vec()
}

/// The value the program wrote for `name`, and `None` for a name it wrote none for.
fn value_of(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// The fields of one row of a table the guest wrote, split the way a program reading it does.
fn fields(row: &str) -> Vec<&str> {
    row.split_whitespace().collect()
}

/// RULE: a running container's `/proc/mounts` describes the container's OWN filesystems — its
/// root, the proc filesystem itself, and one row per declared mount point naming the device and
/// the filesystem type that was really attached there — `/proc/partitions` names each attached
/// block device at its capacity in 1024-byte blocks, and `df` reports the space on the
/// filesystem a path inside a mount is on.
#[tokio::test]
async fn a_running_container_reads_its_own_mounts_and_devices_out_of_proc() {
    let case = "the container's procfs";
    let router = emulator();
    cluster_with_capacity(&router, CLUSTER, case).await;
    let (status, body) = logs(
        &router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateLogGroup to answer 200, got {status} with {body}"
    );

    // Every row's task is launched FIRST and read afterwards: the runs happen in parallel in the
    // one emulator, so the suite waits for the longest of them rather than for their sum.
    let mut launched: Vec<(&Row, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let family = format!("procfs{index}");
        register(&router, &family, row).await;
        launched.push((row, run_task(&router, &family, row).await));
    }

    for (row, arn) in &launched {
        let case = row.case;
        let lines = written_lines(&router, arn, case).await;
        let mounts = section(&lines, MOUNTS_BEGIN, MOUNTS_END, case);

        // The container's own root and the proc filesystem are mounts too, so the table carries
        // a row for each of them whatever the task definition declares.
        let root = format!("{ROOT_FILESYSTEM} / {ROOT_FILESYSTEM}");
        assert!(
            mounts.iter().any(|written| written.starts_with(&root)),
            "case {case:?}: expected a row for the container's own root, got {mounts:?}"
        );
        assert!(
            mounts
                .iter()
                .any(|written| fields(written).get(1..3) == Some(&["/proc", "proc"])),
            "case {case:?}: expected a row for the proc filesystem itself, got {mounts:?}"
        );

        // ... and exactly one row for the mount point the container declared, which is the row
        // a client greps the table for.
        let declared: Vec<&String> = mounts
            .iter()
            .filter(|written| fields(written).get(1) == Some(&row.path))
            .collect();
        assert_eq!(
            declared.len(),
            1,
            "case {case:?}: expected exactly one mount at {}, got {declared:?} in {mounts:?}",
            row.path
        );
        let written = fields(declared[0]);
        let expected_device = match &row.volume {
            // The first volume attached to a task is the second namespace of the machine: the
            // task's own root storage takes the first.
            Some(_) => "/dev/nvme1n1".to_string(),
            // A volume this emulator holds the files of itself is a bind of the storage the
            // container's own root filesystem is on, so it names that filesystem.
            None => ROOT_FILESYSTEM.to_string(),
        };
        let expected_type = row
            .volume
            .as_ref()
            .map_or(ROOT_FILESYSTEM, |volume| volume.formatted_as);
        assert_eq!(
            written.first(),
            Some(&expected_device.as_str()),
            "case {case:?}: expected the mount to name the device it was attached as, got \
             {written:?}"
        );
        assert_eq!(
            written.get(2),
            Some(&expected_type),
            "case {case:?}: expected the filesystem type the volume was formatted with, got \
             {written:?}"
        );
        let options = written.get(3).copied().unwrap_or_default();
        assert_eq!(
            options.starts_with("ro,"),
            row.read_only,
            "case {case:?}: expected the options of a mount whose readOnly is {}, got \
             {written:?}",
            row.read_only
        );
        assert_eq!(
            written.get(4..6),
            Some(&["0", "0"][..]),
            "case {case:?}: expected the two columns a procfs row writes as zero, got {written:?}"
        );
        // The documented way a client asks the table about one mount point answers that same
        // row, because it is read out of the same published file.
        let greped = value_of(&lines, "GREP");
        assert_eq!(
            greped.as_deref(),
            Some(declared[0].as_str()),
            "case {case:?}: expected a grep of the mount point to answer its own row, got \
             {greped:?}"
        );

        // The partition list names the attached device at the capacity the launch asked for,
        // and names nothing at all for a volume that is on no device.
        let partitions = section(&lines, PARTITIONS_BEGIN, PARTITIONS_END, case);
        assert_eq!(
            partitions.first().map(String::as_str),
            Some("major minor  #blocks  name"),
            "case {case:?}: expected the header the kernel writes, got {partitions:?}"
        );
        let devices: Vec<Vec<&str>> = partitions
            .iter()
            .skip(1)
            .filter(|written| !written.trim().is_empty())
            .map(|written| fields(written))
            .collect();
        match &row.volume {
            Some(volume) => {
                let blocks = (volume.size_gib * BLOCKS_PER_GIB).to_string();
                assert_eq!(
                    devices,
                    vec![vec!["259", "1", blocks.as_str(), "nvme1n1"]],
                    "case {case:?}: expected the attached device at {blocks} blocks, got \
                     {partitions:?}"
                );
            }
            None => assert!(
                devices.is_empty(),
                "case {case:?}: expected no device at all, got {partitions:?}"
            ),
        }

        // What `df` reports for a path inside the mount is that filesystem's own space: it is on
        // the volume's device, mounted where the container's mount point is, and a little under
        // the capacity of the device, because the filesystem's own structures occupy part of it.
        if let Some(volume) = &row.volume {
            let storage = section(&lines, STORAGE_BEGIN, STORAGE_END, case);
            let reported = storage
                .last()
                .unwrap_or_else(|| panic!("case {case:?}: expected a df row, got {storage:?}"));
            let columns = fields(reported);
            assert_eq!(
                columns.first(),
                Some(&expected_device.as_str()),
                "case {case:?}: expected df to name the volume's device, got {columns:?}"
            );
            assert_eq!(
                columns.last(),
                Some(&row.path),
                "case {case:?}: expected df to report the mount point, got {columns:?}"
            );
            let device_blocks = volume.size_gib * BLOCKS_PER_GIB;
            let size: u64 = columns
                .get(1)
                .and_then(|size| size.parse().ok())
                .unwrap_or_else(|| panic!("case {case:?}: expected a block count, got {columns:?}"));
            assert!(
                size < device_blocks && size > device_blocks - device_blocks / 4,
                "case {case:?}: expected a little under {device_blocks} blocks, got {size}"
            );
        }

        // And a writable mount is the filesystem the program really works over: what it wrote
        // through the mount the table describes is what it reads back.
        if !row.read_only {
            let wrote = value_of(&lines, "WROTE");
            assert_eq!(
                wrote.as_deref(),
                Some(MARKER),
                "case {case:?}: expected the bytes written through the mount back, got {wrote:?}"
            );
        }
    }
}
