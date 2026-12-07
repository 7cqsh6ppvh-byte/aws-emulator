// SPDX-License-Identifier: CC0-1.0

//! Whether the program a container's argument vector names is one the container runtime can
//! EXEC out of the image that container runs — driven end to end over the wire with Amazon ECR
//! and IAM mounted beside Amazon ECS on one engine, so every repository, blob, layer, image and
//! role is created through the OWNING service's own API.
//!
//! The rule under test, over the whole class rather than one entry point:
//!
//! > A container is CREATED by exec'ing the first word of its argument vector — its entry point
//! > followed by its command (`ContainerDefinition$entryPoint` is "the entry point that's
//! > passed to the container" and `ContainerDefinition$command` "the command that's passed to
//! > the container", which "overrides the default command from the Docker image") — and a
//! > program named by a PATH is exec'd out of the image's own filesystem, which is "a changeset
//! > of the filesystem" each of its layers carries. So a container whose vector names a path the
//! > image it runs carries no file at has no process the runtime can start: the task never runs.
//! > It reaches the terminal `STOPPED` status with `Task$stopCode` `TaskFailedToStart` ("the stop
//! > code indicating why a task was stopped", `smithy_query(query="shape",
//! > shape="TaskStopCode")` -> EssentialContainerExited, InfrastructureHealth,
//! > ServiceSchedulerInitiated, SpotInterruption, TaskFailedToStart, TerminationNotice,
//! > UserInitiated) and the container runtime's `CannotStartContainerError`, naming the exec it
//! > could not make — reported as the task's `stoppedReason` and as the `Container$reason` of
//! > the container that could not be created — with NO `startedAt` on the task and NO `exitCode`
//! > on the container, because no process of it ever ran. `EssentialContainerExited` is the other
//! > class: `Container$exitCode` is "the exit code returned from the container", so it belongs to
//! > a container that DID start, ran and ended.
//! >
//! > The image it did fetch is still reported, by the digest the registry resolved
//! > (`Container$imageDigest`), and the stop is not a fetch failure.
//!
//! The rows differ along what that rule generalises over:
//!
//! * WHERE the vector comes from — the image's own configuration, the container definition's
//!   `entryPoint`, and the launch's `containerOverrides` command;
//! * the FORM of its first word — an absolute path, a path carrying arguments after it, and a
//!   bare name, which a runtime searches for on the image's own `PATH` rather than stats;
//! * whether the image PROVIDES that path — a text file of its layer, a member of its layer
//!   whose bytes are not text (which is what an executable is), and a path no member sits at;
//! * whether the program is one the CONTAINER provides wherever its image keeps it (a shell);
//! * and whether anything states the image's filesystem at all: a layer that is no archive
//!   carries no member this registry can read, which is no claim that the image is empty.
//!
//! Nothing here reaches into either state struct: every value asserted is read back through
//! `DescribeTasks`, and every wait is a poll for the CONDITION.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    ecr, emulator_with_ecr_and_iam, iam, list, ok, poll_until, register_instance, string, ACCOUNT,
    SIGNED_REGION,
};
use crate::task_lifecycle::container;

/// The cluster every task below runs in.
const CLUSTER: &str = "execability";

/// The EC2 instance id the cluster's one container instance is registered under: "The EC2
/// launch type runs your tasks on Amazon EC2 instances registered to your cluster", so a
/// cluster with none has nowhere to place a task.
const CAPACITY_INSTANCE_ID: &str = "i-0c0ffee0c0ffee0e7";

/// The tag every image below is pushed under.
const IMAGE_TAG: &str = "1";

/// `Task$lastStatus` of a task that has stopped, and of one that is running.
const STOPPED: &str = "STOPPED";
const RUNNING: &str = "RUNNING";

/// `Task$stopCode` of a task Amazon ECS could not launch the containers of, and of one whose
/// essential container exited. Spelled out here rather than imported, so a wrong constant in
/// the implementation cannot make a test pass.
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";

/// The error class a container runtime reports a container it could not CREATE under, which is
/// the fixed part of such a `stoppedReason`, and the one it reports a failed FETCH under.
const CANNOT_START: &str = "CannotStartContainerError";
const CANNOT_PULL: &str = "CannotPullContainerError";

/// The path the script-carrying layers below hold their one text member at, and what it holds.
const CARRIED_SCRIPT: &str = "/app/start.sh";
const CARRIED_SCRIPT_BYTES: &str = "#!/bin/sh\necho started\n";

/// The path the layer of one row holds a member whose bytes are NOT text at, and those bytes:
/// an ELF header's magic, which is what a compiled program in an image is made of.
const CARRIED_PROGRAM: &str = "/app/server";
const CARRIED_PROGRAM_BYTES: &[u8] = &[0x7f, b'E', b'L', b'F', 0x02, 0x01, 0x01, 0x00, 0xff, 0xfe];

/// What ONE row's layer carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    /// A gzip-compressed tar archive holding one TEXT member ([`CARRIED_SCRIPT`]).
    Script,
    /// One holding a member whose bytes are not text ([`CARRIED_PROGRAM`]).
    Program,
    /// Bytes that are no archive at all, so this registry reads no member of them — which
    /// states nothing about what the image carries.
    NotAnArchive,
}

impl Layer {
    /// The blob this layer is pushed as.
    fn blob(self) -> Vec<u8> {
        match self {
            Self::Script => archive(CARRIED_SCRIPT, CARRIED_SCRIPT_BYTES.as_bytes()),
            Self::Program => archive(CARRIED_PROGRAM, CARRIED_PROGRAM_BYTES),
            Self::NotAnArchive => b"these bytes are no tar archive".to_vec(),
        }
    }
}

/// A gzip-compressed tar archive carrying `bytes` at `path` — one image layer, which the OCI
/// image specification describes as "a changeset of the filesystem".
fn archive(path: &str, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;

    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o755);
    header.set_mtime(0);
    header.set_cksum();
    builder
        .append_data(&mut header, path.trim_start_matches('/'), bytes)
        .expect("the test archive is well formed");
    let archive = builder.into_inner().expect("the test archive closes");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder
        .write_all(&archive)
        .expect("the test archive compresses");
    encoder.finish().expect("the test archive compresses")
}

/// The digest of `content` in the `sha256:<hex>` form a registry addresses a blob by, computed
/// here rather than taken from the registry's answer.
fn blob_digest(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    format!("sha256:{}", hex::encode(Sha256::digest(content)))
}

/// Put `content` into `repository` as a blob, through the documented push sequence —
/// `InitiateLayerUpload`, `UploadLayerPart`, `CompleteLayerUpload` — and answer the digest the
/// registry registered it under, which is the digest a manifest references it by.
async fn push_blob(
    router: &MultiServiceRouter,
    repository: &str,
    content: &[u8],
    case: &str,
) -> String {
    let opened = ecr(
        router,
        "InitiateLayerUpload",
        json!({ "repositoryName": repository }),
        case,
    )
    .await;
    let upload_id = string(&opened, "uploadId", case);
    let last = i64::try_from(content.len()).expect("a test blob fits in an i64") - 1;
    ecr(
        router,
        "UploadLayerPart",
        json!({
            "repositoryName": repository,
            "uploadId": upload_id,
            "partFirstByte": 0,
            "partLastByte": last,
            "layerPartBlob": aws_smithy_types::base64::encode(content),
        }),
        case,
    )
    .await;
    let completed = ecr(
        router,
        "CompleteLayerUpload",
        json!({
            "repositoryName": repository,
            "uploadId": upload_id,
            "layerDigests": [blob_digest(content)],
        }),
        case,
    )
    .await;
    string(&completed, "layerDigest", case)
}

/// Create `repository` and push ONE image into it: the layer `layer` carries and the
/// configuration document `configuration`, each pushed as the blob the manifest references, so
/// the registry really holds what the image declares AND what it carries.
///
/// Answers the image reference a container definition names it by: the registry URI of this
/// account's registry in the Region the requests are signed for (Amazon ECR User Guide, the
/// registry URI a pull uses).
async fn push_image(
    router: &MultiServiceRouter,
    repository: &str,
    layer: Layer,
    configuration: &str,
    case: &str,
) -> String {
    ecr(
        router,
        "CreateRepository",
        json!({ "repositoryName": repository }),
        case,
    )
    .await;
    let bytes = layer.blob();
    let layer_digest = push_blob(router, repository, &bytes, case).await;
    let config_digest = push_blob(router, repository, configuration.as_bytes(), case).await;
    let manifest = json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.docker.distribution.manifest.v2+json",
        "config": {
            "mediaType": "application/vnd.docker.container.image.v1+json",
            "digest": config_digest,
            "size": configuration.len(),
        },
        "layers": [{
            "mediaType": "application/vnd.docker.image.rootfs.diff.tar.gzip",
            "digest": layer_digest,
            "size": bytes.len(),
        }],
    });
    ecr(
        router,
        "PutImage",
        json!({
            "repositoryName": repository,
            "imageManifest": manifest.to_string(),
            "imageTag": IMAGE_TAG,
        }),
        case,
    )
    .await;
    format!("{ACCOUNT}.dkr.ecr.{SIGNED_REGION}.amazonaws.com/{repository}:{IMAGE_TAG}")
}

/// The configuration document an image whose `config.Entrypoint` is `entry_point` carries —
/// and one declaring no program at all where a row names none (the `config` object and both of
/// its program members are optional in the Docker and OCI image-configuration specifications).
fn configuration(entry_point: Option<&[&str]>) -> String {
    let configured = match entry_point {
        Some(entry_point) => json!({ "Entrypoint": entry_point }),
        None => json!({}),
    };
    json!({
        "architecture": "amd64",
        "os": "linux",
        "config": configured,
        "rootfs": { "type": "layers" },
    })
    .to_string()
}

/// Create the execution role Amazon ECS pulls as, through IAM's own API, carrying an inline
/// document that allows the calls a pull of a private image makes — and answer its ARN.
async fn execution_role(router: &MultiServiceRouter, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }]
    })
    .to_string();
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        name,
    )
    .await;
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [
                "ecr:GetAuthorizationToken",
                "ecr:BatchGetImage",
                "ecr:GetDownloadUrlForLayer",
            ],
            "Resource": "*",
        }],
    })
    .to_string();
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "pull".to_string()),
            ("PolicyDocument", grant),
        ],
        name,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Create the cluster the tasks below run in, with ONE container instance registered into it.
async fn cluster(router: &MultiServiceRouter, case: &str) {
    ok(router, "CreateCluster", json!({ "clusterName": CLUSTER }), case).await;
    register_instance(router, CLUSTER, CAPACITY_INSTANCE_ID, case).await;
}

/// Register one revision of `row`'s family running `image` as `execution_role` — with the
/// `entryPoint` and `command` the row names — and place one task of it, overriding the
/// container's command where the row states that instead. Answers the task's ARN.
async fn run(
    router: &MultiServiceRouter,
    row: &Row,
    image: &str,
    execution_role: &str,
) -> String {
    let case = row.case;
    let mut app = container("app", image);
    if let Some(entry_point) = row.entry_point {
        app["entryPoint"] = json!(entry_point);
    }
    if let Some(command) = row.command {
        app["command"] = json!(command);
    }
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "containerDefinitions": [app],
            "executionRoleArn": execution_role,
        }),
        case,
    )
    .await;
    let mut request = json!({ "cluster": CLUSTER, "taskDefinition": row.family });
    if let Some(command) = row.override_command {
        request["overrides"] = json!({
            "containerOverrides": [{ "name": "app", "command": command }],
        });
    }
    let body = ok(router, "RunTask", request, case).await;
    let placed = list(&body, "tasks", case);
    let task = placed
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected RunTask to place one task, got {body}"));
    string(task, "taskArn", case)
}

/// Read ONE task back through `DescribeTasks` — the stored record, not the answer of the call
/// that placed it.
async fn describe(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    body["tasks"]
        .as_array()
        .and_then(|tasks| tasks.first().cloned())
        .unwrap_or_else(|| panic!("case {case:?}: expected one task back, got {body}"))
}

/// Poll one task until it has SETTLED at a status its launch decided — `RUNNING` for a task
/// whose containers were created, `STOPPED` for one that was not — and answer that record.
async fn settled(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    poll_until(
        case,
        &format!("the task to settle at {RUNNING} or {STOPPED}"),
        || describe(router, task_arn, case),
        |task| {
            let status = task["lastStatus"].as_str().unwrap_or_default();
            status == RUNNING || status == STOPPED
        },
    )
    .await
}

/// Poll one task until it reaches the terminal `STOPPED` status, and answer that record.
async fn stopped(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    poll_until(
        case,
        &format!("the task to reach {STOPPED}"),
        || describe(router, task_arn, case),
        |task| task["lastStatus"].as_str() == Some(STOPPED),
    )
    .await
}

/// The one container of `task`.
fn only_container(task: &Value, case: &str) -> Value {
    let containers = list(task, "containers", case);
    containers
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task's one container, got {task}"))
}

/// What a row expects of the task it placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The runtime could not exec the program the vector named, so the task never ran.
    NoSuchProgram {
        /// The word the `stoppedReason` must name as the exec it could not make.
        exec: &'static str,
    },
    /// The container WAS created: the task is running, whatever this emulator then performs
    /// of its program.
    Created,
    /// The container was created and its program ran to an exit status of its own.
    Ran {
        /// `Container$exitCode`: "the exit code returned from the container".
        exit_code: i64,
    },
}

/// One row: the repository and family it uses, the layer its image carries, the program its
/// image's configuration declares, the vector its definition and launch name, and the outcome
/// the task it places must reach.
struct Row {
    case: &'static str,
    family: &'static str,
    layer: Layer,
    /// `config.Entrypoint` of the pushed image, and `None` for an image declaring no program.
    declared: Option<&'static [&'static str]>,
    entry_point: Option<&'static [&'static str]>,
    command: Option<&'static [&'static str]>,
    override_command: Option<&'static [&'static str]>,
    expected: Outcome,
}

/// A program that ends at once, named by the path a shell is installed at — a program the
/// container provides wherever its image keeps it.
const SHELL_PROGRAM: [&str; 3] = ["/bin/sh", "-c", "exit 0"];

const ROWS: &[Row] = &[
    Row {
        case: "an image whose entry point names a file its own layer carries",
        family: "carriedscript",
        layer: Layer::Script,
        declared: Some(&[CARRIED_SCRIPT]),
        entry_point: None,
        command: None,
        override_command: None,
        expected: Outcome::Created,
    },
    Row {
        case: "an image whose layer carries a member whose bytes are not text, which is still a \
               program its entry point can name",
        family: "carriedprogram",
        layer: Layer::Program,
        declared: Some(&[CARRIED_PROGRAM]),
        entry_point: None,
        command: None,
        override_command: None,
        expected: Outcome::Created,
    },
    Row {
        case: "an image whose entry point names a path its layer carries no member at",
        family: "missingprogram",
        layer: Layer::Script,
        declared: Some(&["/nonexistent"]),
        entry_point: None,
        command: None,
        override_command: None,
        expected: Outcome::NoSuchProgram {
            exec: "/nonexistent",
        },
    },
    Row {
        case: "an image whose entry point names such a path WITH arguments after it, which the \
               runtime stats the program alone",
        family: "missingwithargs",
        layer: Layer::Script,
        declared: Some(&["/usr/local/bin/serve", "--port", "8080"]),
        entry_point: None,
        command: None,
        override_command: None,
        expected: Outcome::NoSuchProgram {
            exec: "/usr/local/bin/serve",
        },
    },
    Row {
        case: "the container DEFINITION's own entryPoint naming a path the image carries \
               nothing at",
        family: "definedmissing",
        layer: Layer::Script,
        declared: None,
        entry_point: Some(&["/opt/app/run"]),
        command: Some(&["--once"]),
        override_command: None,
        expected: Outcome::NoSuchProgram {
            exec: "/opt/app/run",
        },
    },
    Row {
        case: "the LAUNCH's own container override naming such a path",
        family: "overriddenmissing",
        layer: Layer::Script,
        declared: None,
        entry_point: None,
        command: None,
        override_command: Some(&["/opt/app/run"]),
        expected: Outcome::NoSuchProgram {
            exec: "/opt/app/run",
        },
    },
    Row {
        case: "a vector naming a program the CONTAINER provides, which the image keeps wherever \
               it keeps it",
        family: "shellprogram",
        layer: Layer::Script,
        declared: None,
        entry_point: None,
        command: Some(&SHELL_PROGRAM),
        override_command: None,
        expected: Outcome::Ran { exit_code: 0 },
    },
    Row {
        case: "an image whose entry point names a BARE name, which a runtime searches for on \
               the image's own PATH",
        family: "barename",
        layer: Layer::Script,
        declared: Some(&["appserver"]),
        entry_point: None,
        command: None,
        override_command: None,
        expected: Outcome::Created,
    },
    Row {
        case: "an image whose layer is no archive at all, so nothing states what it carries",
        family: "unreadablelayer",
        layer: Layer::NotAnArchive,
        declared: Some(&["/nonexistent"]),
        entry_point: None,
        command: None,
        override_command: None,
        expected: Outcome::Created,
    },
];

/// RULE: a container is created by exec'ing the first word of its argument vector, and a word
/// naming a PATH is exec'd out of the image's own filesystem — so a container whose vector
/// names a path the image it runs carries no member at has no process to start: that task
/// never runs. It reaches `STOPPED` with `TaskFailedToStart` and the runtime's
/// `CannotStartContainerError` naming the exec, on the task and on the container that could
/// not be created, with no `startedAt` and no `exitCode` — while the image it DID fetch is
/// still reported by the digest the registry resolved. Every other vector is a container the
/// runtime creates: one whose path the image carries a member at (text or not), one naming a
/// program the container itself provides, one naming a bare name resolved on the image's own
/// `PATH`, and one whose image this registry reads no member of at all.
#[tokio::test]
async fn a_container_whose_program_its_image_lacks_is_never_started() {
    let router = emulator_with_ecr_and_iam();
    cluster(&router, "the cluster").await;
    let role = execution_role(&router, "execabilityrole").await;

    // Every row's image pushed and its task placed first, so one pass of launches is read back.
    let mut launched: Vec<(&Row, String, String)> = Vec::new();
    for row in ROWS {
        let image = push_image(
            &router,
            row.family,
            row.layer,
            &configuration(row.declared),
            row.case,
        )
        .await;
        let task_arn = run(&router, row, &image, &role).await;
        launched.push((row, image, task_arn));
    }

    for (row, image, task_arn) in &launched {
        let case = row.case;
        match row.expected {
            Outcome::NoSuchProgram { exec } => {
                let task = stopped(&router, task_arn, case).await;
                assert_eq!(
                    string(&task, "stopCode", case),
                    TASK_FAILED_TO_START,
                    "case {case:?}: expected the stop code of a task that never started, got \
                     {task}"
                );
                let reason = string(&task, "stoppedReason", case);
                assert!(
                    reason.contains(CANNOT_START),
                    "case {case:?}: expected the stoppedReason to report {CANNOT_START}, got \
                     {reason:?}"
                );
                assert!(
                    !reason.contains(CANNOT_PULL),
                    "case {case:?}: the image was fetched, so the stop is no fetch failure, got \
                     {reason:?}"
                );
                assert!(
                    reason.contains(&format!("exec: {exec:?}")),
                    "case {case:?}: expected the reason to name the exec of {exec:?}, got \
                     {reason:?}"
                );
                // "The Unix timestamp for the time when the task started (the task
                // transitioned from the PENDING state to the RUNNING state)" — a task that
                // never ran has none.
                assert_eq!(
                    task.get("startedAt"),
                    None,
                    "case {case:?}: expected no startedAt on a task that never ran, got {task}"
                );
                let reported = only_container(&task, case);
                assert_eq!(
                    string(&reported, "reason", case),
                    reason,
                    "case {case:?}: expected the container that could not be created to report \
                     the same detail, got {reported}"
                );
                assert_eq!(
                    reported.get("exitCode"),
                    None,
                    "case {case:?}: expected no exitCode on a container that never ran, got \
                     {reported}"
                );
                // The FETCH happened: the digest the registry resolved is reported for the
                // image the container was going to run.
                assert!(
                    reported["imageDigest"]
                        .as_str()
                        .is_some_and(|digest| digest.starts_with("sha256:")),
                    "case {case:?}: expected the digest the registry resolved {image} to, got \
                     {reported}"
                );
            }
            Outcome::Created => {
                let task = settled(&router, task_arn, case).await;
                assert_eq!(
                    string(&task, "lastStatus", case),
                    RUNNING,
                    "case {case:?}: expected a task whose container the runtime created, got \
                     {task}"
                );
                for member in ["stopCode", "stoppedReason"] {
                    assert_eq!(
                        task.get(member),
                        None,
                        "case {case:?}: expected no {member} on a task that was started, got \
                         {task}"
                    );
                }
            }
            Outcome::Ran { exit_code } => {
                let task = stopped(&router, task_arn, case).await;
                assert_eq!(
                    string(&task, "stopCode", case),
                    ESSENTIAL_CONTAINER_EXITED,
                    "case {case:?}: expected the stop code of a task whose container exited, \
                     got {task}"
                );
                let reported = only_container(&task, case);
                assert_eq!(
                    reported["exitCode"].as_i64(),
                    Some(exit_code),
                    "case {case:?}: expected the status the container's program ended with, got \
                     {reported}"
                );
            }
        }
    }
}
