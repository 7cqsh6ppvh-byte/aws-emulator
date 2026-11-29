// SPDX-License-Identifier: CC0-1.0

//! The MANIFEST DIGEST a container reports for an image the gallery this emulator serves
//! PUBLISHES — driven end to end over the shared wire harness in [`crate::ecs_wire`], so every
//! value asserted is read back through `DescribeTasks`.
//!
//! The rule under test: **a pull resolves an image reference to a manifest, so a container
//! whose image a registry this emulator holds SERVED reports the digest of the manifest that
//! registry resolved (`Container$imageDigest`, "The container image manifest digest") — one
//! release, one digest, whichever spelling of it a reference carries — and a container whose
//! image no registry here resolved reports none, because no manifest of it was fetched to
//! digest.** The private registry already answers that way for an image it holds
//! ([`crate::ecr_image_pull`]); the releases the public gallery publishes are the same
//! question asked of the registry that serves them.
//!
//! The rows differ along what the rule generalises over: WHICH release of the mirrored
//! catalogue the reference names (three repositories, and three releases of one of them), HOW
//! the reference spells the registry that serves it (no host at all, the mirrored namespace
//! written out, the registry's two hosts, the gallery alias that mirrors it), whether the
//! reference names a TAG at all (a reference that names none asks for the moving release a
//! container runtime completes it with), and whether a registry this emulator holds answers
//! for the reference at all (a repository the mirrored catalogue publishes whose releases are
//! not held here, a registry this emulator holds no store for, a gallery alias it was not
//! assigned).
//!
//! What is asserted of a digest is its FORM and its identity — `sha256:` and the 64 hexadecimal
//! digits of that algorithm's output, equal for every spelling of one release and distinct
//! between releases, and the same on a second read — never one run's value: the digest is the
//! registry's own, computed over the manifest it publishes for the release.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, list, ok, poll_until, service, string,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "publisheddigest";

/// The algorithm half of the digest a manifest is addressed by, as an OCI digest spells it.
const SHA256_PREFIX: &str = "sha256:";

/// How many hexadecimal digits the hex half of a `sha256` digest carries.
const SHA256_HEX_DIGITS: usize = 64;

/// `Task$lastStatus` of a task whose containers are running.
const RUNNING: &str = "RUNNING";

/// A program that keeps the container up for as long as its task lives, so every row's task
/// settles the same way whatever the image it ran declares as its own program.
const STAYS_UP: [&str; 3] = ["sh", "-c", "while true; do sleep 1; done"];

/// One row: the reference a revision runs, and WHICH release it names — the key rows that name
/// one release share, and `None` for a reference no registry this emulator holds answers for.
struct Row {
    case: &'static str,
    family: &'static str,
    image: &'static str,
    release: Option<&'static str>,
}

/// The rows, each its own revision in the one cluster.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a release of a held repository, by the bare repository name",
            family: "digestbarename",
            image: "busybox:1.36",
            release: Some("busybox:1.36"),
        },
        Row {
            case: "the same release under the namespace the mirrored images live in",
            family: "digestnamespaced",
            image: "library/busybox:1.36",
            release: Some("busybox:1.36"),
        },
        Row {
            case: "the same release under that registry's own host",
            family: "digesthosted",
            image: "docker.io/library/busybox:1.36",
            release: Some("busybox:1.36"),
        },
        Row {
            case: "the same release under that registry's index host",
            family: "digestindexhost",
            image: "index.docker.io/busybox:1.36",
            release: Some("busybox:1.36"),
        },
        Row {
            case: "the same release through the gallery alias that mirrors it",
            family: "digestmirroralias",
            image: "public.ecr.aws/docker/library/busybox:1.36",
            release: Some("busybox:1.36"),
        },
        Row {
            case: "another release of that same repository",
            family: "digestotherrelease",
            image: "busybox:1.37",
            release: Some("busybox:1.37"),
        },
        Row {
            case: "a reference that names no tag, which asks for the moving release",
            family: "digestnotag",
            image: "busybox",
            release: Some("busybox:latest"),
        },
        Row {
            case: "that same moving release, named",
            family: "digestmovingtag",
            image: "busybox:latest",
            release: Some("busybox:latest"),
        },
        Row {
            case: "a release of another held repository",
            family: "digestsecondrepository",
            image: "nginx:1.27",
            release: Some("nginx:1.27"),
        },
        Row {
            case: "a release of a third held repository",
            family: "digestthirdrepository",
            image: "httpd:2.4",
            release: Some("httpd:2.4"),
        },
        Row {
            // `maven` is a repository the mirrored catalogue publishes and this emulator holds
            // no image of, so nothing here knows which manifest its releases resolve to.
            case: "a repository the catalogue publishes whose releases are not held",
            family: "digestunheldrelease",
            image: "maven:3",
            release: None,
        },
        Row {
            case: "a repository of another registry altogether",
            family: "digestotherregistry",
            image: "registry.example.com/library/busybox:1.36",
            release: None,
        },
        Row {
            case: "a gallery alias this emulator was not assigned",
            family: "digestotheralias",
            image: "public.ecr.aws/nginx/nginx:latest",
            release: None,
        },
    ]
}

/// Register one Fargate-compatible `awsvpc` revision of `family` running `image`, and answer
/// its ARN.
async fn register(router: &MultiServiceRouter, family: &str, image: &str, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": "app",
                "image": image,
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

/// Run one task of `family` and answer its ARN.
async fn run(router: &MultiServiceRouter, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    let task = tasks
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected RunTask to place one task, got {body}"));
    string(task, "taskArn", case)
}

/// One task, as `DescribeTasks` reports it.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected one task back, got {body}"))
}

/// That task once its containers are RUNNING — which is after its images were fetched — read
/// again until they are.
async fn running_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    poll_until(
        case,
        "the task to reach RUNNING, which is after its image was fetched",
        || describe_task(router, task_arn, case),
        |task| task["lastStatus"] == json!(RUNNING),
    )
    .await
}

/// The one container of `task`.
fn only_container(task: &Value, case: &str) -> Value {
    let containers = list(task, "containers", case);
    assert_eq!(
        containers.len(),
        1,
        "case {case:?}: expected the one container of the revision, got {task}"
    );
    containers
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the container, got {task}"))
}

/// Whether `digest` is spelled as the `sha256` digest of a manifest: the algorithm this
/// registry addresses content by, then that algorithm's output in lower-case hexadecimal.
fn is_sha256_digest(digest: &str) -> bool {
    digest.strip_prefix(SHA256_PREFIX).is_some_and(|hex| {
        hex.len() == SHA256_HEX_DIGITS
            && hex
                .chars()
                .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit))
    })
}

#[tokio::test]
async fn a_container_reports_the_digest_of_the_manifest_the_gallery_publishes_for_its_release() {
    let router = service();
    create_cluster(&router, CLUSTER, "published digest").await;

    let rows = rows();
    for row in &rows {
        register(&router, row.family, row.image, row.case).await;
    }
    // Every task is placed first and read afterwards: each settles on its own clock, so the
    // whole table costs one start rather than one per row.
    let mut placed = Vec::new();
    for row in &rows {
        placed.push(run(&router, row.family, row.case).await);
    }

    // The digest each RELEASE was reported under, so the rows that name one release are
    // compared against each other rather than against a value written here.
    let mut by_release: BTreeMap<&str, String> = BTreeMap::new();
    for (row, task_arn) in rows.iter().zip(&placed) {
        let case = row.case;
        let task = running_task(&router, task_arn, case).await;
        let container = only_container(&task, case);
        let Some(release) = row.release else {
            assert_eq!(
                container.get("imageDigest").and_then(Value::as_str),
                None,
                "case {case:?}: expected no imageDigest for {}, which no registry of this \
                 emulator resolved, got {container}",
                row.image
            );
            continue;
        };
        let digest = string(&container, "imageDigest", case);
        assert!(
            is_sha256_digest(&digest),
            "case {case:?}: expected the sha256 manifest digest of {}, got {digest:?}",
            row.image
        );
        // A read reports: the same container read again carries the same digest.
        let again = only_container(&describe_task(&router, task_arn, case).await, case);
        assert_eq!(
            string(&again, "imageDigest", case),
            digest,
            "case {case:?}: expected the digest of {} to be the same on a second read, got \
             {again}",
            row.image
        );
        match by_release.get(release) {
            // One release, one manifest: every spelling of it reports the one digest.
            Some(first) => assert_eq!(
                &digest, first,
                "case {case:?}: expected {} to report the digest the release {release:?} \
                 already reported, got {digest:?} against {first:?}",
                row.image
            ),
            None => {
                by_release.insert(release, digest);
            }
        }
    }

    // And two different releases are two different manifests, so no two of them share a
    // digest — which is what makes the value identify the image a container ran.
    let digests: Vec<&String> = by_release.values().collect();
    for (index, digest) in digests.iter().enumerate() {
        for other in &digests[index + 1..] {
            assert_ne!(
                digest, other,
                "case {:?}: expected two releases to report two digests, got {digest:?} twice \
                 across {by_release:?}",
                "distinct releases"
            );
        }
    }
    assert_eq!(
        by_release.len(),
        5,
        "case {:?}: expected the five releases the rows name to be reported, got {by_release:?}",
        "distinct releases"
    );
}
