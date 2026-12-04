// SPDX-License-Identifier: CC0-1.0

//! The PULL OUTCOME a pod reports for an image of the public gallery's mirror of the Docker
//! Official Images.
//!
//! The RULE under test: **a container runs an image, and the kubelet of the node that took the
//! pod fetches that image before it creates the container — so the pod reports what the
//! registry the reference addresses answered: a `Pulling` and then a `Pulled` event, with the
//! manifest digest that registry resolved reported as the container's `imageID`, for a release
//! the registry serves; and a `Failed` naming the refusal, `Error: ErrImagePull`, the back-off
//! and the container waiting on `ImagePullBackOff` for one it will not. The public gallery
//! serves an ANONYMOUS pull, and it answers for every repository its mirror of the Docker
//! Official Images publishes — that mirror's repository catalogue is a published fact — so a
//! reference into a repository that catalogue lists is SERVED and one into a name it does not
//! list names no repository at all, while the few repositories this emulator also holds the
//! releases of refine their own: a tag such an entry publishes no release under names no image.
//! The fetch is the registry's own answer, so whether a program the image declares reaches this
//! emulator at all, and whether it can PERFORM it, is a separate reading taken after the pull
//! and reported on the container rather than on it.** A reference no registry here answers for
//! — another public registry's alias — is nobody's to decide, so no pull is made and no pull
//! event is recorded for it.
//!
//! The rows differ along what the rule generalises over: WHICH repository of that catalogue the
//! reference names and which of its releases (a moving channel, a platform channel, a minor
//! release, a patch release no held tag list could enumerate), whether this emulator holds that
//! repository's own entry (and so the program its image declares, which the shared session then
//! performs) or only the catalogue's listing of it, whether a held entry publishes a release
//! under the tag asked for, whether the catalogue lists the repository at all, and a reference
//! into a registry this emulator holds nothing of.
//!
//! The client is the raw, kubeconfig-built one `kubernetes_api.rs` dials with, and the node the
//! pods are scheduled onto is the one `kubernetes_cluster_resources.rs` registers on a node
//! group of the cluster. Every wait is for a CONDITION, re-read until it holds or a generous
//! deadline passes; nothing here measures elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};

/// How long a polled condition is given before the case fails, and how often it is looked at
/// again. Generous: the spans these cases wait out are the service's own pod-start and
/// image-pull spans.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The container every pod of this suite declares.
const CONTAINER: &str = "app";

/// What the registry must have answered for one row's reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pull {
    /// The gallery served the release. The pod then reports what became of the image's own
    /// program: the status it exited with, or that nothing was performed for it.
    Served(Program),
    /// The gallery would not serve it, so the container waits on the pull.
    Refused,
    /// No registry this emulator holds answers for the reference, so no pull is made and
    /// nothing about one is recorded.
    Undecided,
}

/// What became of the program the served image declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    /// The shared session performs it, and it exited with this status.
    Exited(i32),
    /// The session performs no program of that name, so the container was never created and
    /// claims no exit status — which says nothing about the pull that was served.
    NeverStarted,
}

/// One row: the pod, the image its container runs, and what the registry must have answered.
struct Row {
    case: &'static str,
    pod: &'static str,
    /// The reference the row's container runs, written as a client writes one.
    ///
    /// SOURCE of the mirrored form: the host AWS publishes the gallery at, the alias that
    /// gallery publishes its mirror of the Docker Official Images under, and the namespace those
    /// images carry on the registry it mirrors them from, as the Amazon ECR Public crate holds
    /// them (`state::published_images`).
    image: &'static str,
    expected: Pull,
}

/// The rows. Every reference but the last is into the gallery's mirror of the Docker Official
/// Images, at the host AWS publishes the gallery at.
const ROWS: &[Row] = &[
    Row {
        case: "the platform channel of the smallest official image",
        pod: "mirror-hello-linux",
        image: "public.ecr.aws/docker/library/hello-world:linux",
        // The mirror publishes that repository's releases, and this emulator holds no
        // configuration blob of its image, so nothing states a program for the container to
        // run and nothing is performed for it.
        expected: Pull::Served(Program::NeverStarted),
    },
    Row {
        case: "the moving channel of that same repository",
        pod: "mirror-hello-latest",
        image: "public.ecr.aws/docker/library/hello-world:latest",
        expected: Pull::Served(Program::NeverStarted),
    },
    Row {
        case: "a minor release of another repository of that catalogue",
        pod: "mirror-alpine-minor",
        image: "public.ecr.aws/docker/library/alpine:3.21",
        expected: Pull::Served(Program::NeverStarted),
    },
    Row {
        case: "a patch release of it, which no held tag list could enumerate",
        pod: "mirror-alpine-patch",
        image: "public.ecr.aws/docker/library/alpine:3.21.4",
        expected: Pull::Served(Program::NeverStarted),
    },
    Row {
        case: "a release of a third repository of that catalogue",
        pod: "mirror-postgres",
        image: "public.ecr.aws/docker/library/postgres:latest",
        expected: Pull::Served(Program::NeverStarted),
    },
    Row {
        case: "a release of a repository whose own entry this emulator holds",
        pod: "mirror-busybox",
        image: "public.ecr.aws/docker/library/busybox:1.37",
        // The entry states the program that image declares — the shell its multi-call binary
        // provides — and a shell invoked with no program text reads its commands from a
        // standard input this container has none of, so it runs nothing and exits as a shell
        // that executed no command does.
        expected: Pull::Served(Program::Exited(0)),
    },
    Row {
        case: "a tag that held entry publishes no release under",
        pod: "mirror-busybox-absent",
        image: "public.ecr.aws/docker/library/busybox:no-such-release",
        expected: Pull::Refused,
    },
    Row {
        case: "a repository the mirrored catalogue does not list at all",
        pod: "mirror-unpublished",
        image: "public.ecr.aws/docker/library/no-such-official-image:1.0",
        expected: Pull::Refused,
    },
    Row {
        case: "an alias no registry this emulator holds answers for",
        pod: "mirror-foreign-alias",
        image: "public.ecr.aws/third-party-alias/app:1",
        expected: Pull::Undecided,
    },
];

/// The manifest one row is created from: one container running that row's image and declaring
/// no program of its own, so what runs is the program the IMAGE declares, and a restart policy
/// under which a container that terminates is not started again — the policy a pod reporting
/// the phase its containers reached is admitted under.
fn manifest(row: &Row) -> Value {
    json!({
        "metadata": { "name": row.pod },
        "spec": {
            "restartPolicy": "Never",
            "containers": [{ "name": CONTAINER, "image": row.image }],
        },
    })
}

/// The events the cluster recorded about `pod`, as a client asks for them: the namespace's
/// collection narrowed by the field the API server indexes an event's object by.
async fn pod_events(config: &Kubeconfig, case: &str, pod: &str) -> Vec<Value> {
    let answered = dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/default/events?fieldSelector=involvedObject.name%3D{pod}"),
        None,
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: the pod's events must be served, got {answered:?}"
    );
    answered.body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The event of `pod` carrying `reason` whose message starts with `starts_with`, looked for
/// again until the clock-owed pull has been made; `None` once the deadline passes.
async fn event_until(
    config: &Kubeconfig,
    case: &str,
    pod: &str,
    reason: &str,
    starts_with: &str,
) -> Option<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let found = pod_events(config, case, pod)
            .await
            .into_iter()
            .find(|event| {
                event["reason"] == json!(reason)
                    && event["message"]
                        .as_str()
                        .is_some_and(|message| message.starts_with(starts_with))
            });
        if found.is_some() {
            return found;
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The pod `pod`, read again until `holds` answers true; panics naming `case` when the deadline
/// passes first.
async fn pod_until(
    config: &Kubeconfig,
    case: &str,
    pod: &str,
    what: &str,
    holds: impl Fn(&ApiAnswer) -> bool,
) -> ApiAnswer {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = dial(
            config,
            case,
            "GET",
            &format!("/api/v1/namespaces/default/pods/{pod}"),
            None,
        )
        .await;
        if holds(&read) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}; the last answer was {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The manifest digest a container's `imageID` reports, asserted to be the form a digest of a
/// manifest is: the reference the puller got, followed by the `sha256` of the manifest bytes.
fn resolved_digest(case: &str, status: &Value) -> String {
    let image_id = status["imageID"].as_str().unwrap_or_default().to_string();
    let (_, digest) = image_id.split_once("@sha256:").unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the manifest digest the gallery resolved, got {image_id:?}"
        )
    });
    assert!(
        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "case {case:?}: a manifest digest is 64 hex characters, got {image_id:?}"
    );
    digest.to_string()
}

#[tokio::test]
async fn a_pod_reports_the_pull_the_mirrors_published_catalogue_decides() {
    let cluster = "mirror-pull-cluster";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "pullers").await;
    register_nodes(
        &engine,
        cluster,
        "pullers",
        std::slice::from_ref(&instance(
            "i-0dd4444ddd4444dd4",
            "us-west-2a",
            "t3.medium",
            "10.0.4.44",
        )),
    );

    // The digest each served release resolved to, by case, so two releases of one repository
    // can be compared: a release is identified by the manifest it resolves to, so two of them
    // are not one image.
    let mut resolved: Vec<(&str, String)> = Vec::new();

    for row in ROWS {
        let case = row.case;
        let image = row.image;
        let created = dial(
            &config,
            case,
            "POST",
            "/api/v1/namespaces/default/pods",
            Some(&manifest(row)),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case:?}: the pod must be created, got {created:?}"
        );

        match row.expected {
            Pull::Served(program) => {
                let Some(pulled) = event_until(
                    &config,
                    case,
                    row.pod,
                    "Pulled",
                    &format!("Successfully pulled image \"{image}\""),
                )
                .await
                else {
                    let recorded = pod_events(&config, case, row.pod).await;
                    panic!(
                        "case {case:?}: expected the pull the gallery served, got {recorded:?}"
                    );
                };
                assert_eq!(
                    pulled["type"],
                    json!("Normal"),
                    "case {case:?}: a pull that was served is normal, got {pulled}"
                );
                assert_eq!(
                    pulled["source"]["component"],
                    json!("kubelet"),
                    "case {case:?}: the node's kubelet made the pull, got {pulled}"
                );
                assert_eq!(
                    pulled["involvedObject"]["fieldPath"],
                    json!(format!("spec.containers{{{CONTAINER}}}")),
                    "case {case:?}: the event names the container it is about, got {pulled}"
                );
                assert!(
                    event_until(
                        &config,
                        case,
                        row.pod,
                        "Pulling",
                        &format!("Pulling image \"{image}\"")
                    )
                    .await
                    .is_some(),
                    "case {case:?}: the kubelet records the pull it began, got {:?}",
                    pod_events(&config, case, row.pod).await
                );

                // WHAT THE REGISTRY RESOLVED, and what became of the program that image
                // declares — the second of which is decided after the pull and says nothing
                // about it.
                let read = pod_until(
                    &config,
                    case,
                    row.pod,
                    "the pod to report what its container came to",
                    |read| {
                        let held = &read.body["status"]["containerStatuses"][0];
                        held["state"]["terminated"]["reason"].is_string()
                    },
                )
                .await;
                let held = read.body["status"]["containerStatuses"][0].clone();
                resolved.push((case, resolved_digest(case, &held)));
                let terminated = held["state"]["terminated"].clone();
                match program {
                    Program::Exited(status) => {
                        assert_eq!(
                            terminated["exitCode"],
                            json!(status),
                            "case {case:?}: expected the status the image's program exited \
                             with, got {held}"
                        );
                        assert_eq!(
                            held["started"],
                            json!(true),
                            "case {case:?}: a container whose program ran was started, got \
                             {held}"
                        );
                    }
                    Program::NeverStarted => {
                        assert_eq!(
                            terminated["reason"],
                            json!("StartError"),
                            "case {case:?}: the runtime's reason for a container it could not \
                             start, got {held}"
                        );
                        assert_eq!(
                            held["started"],
                            json!(false),
                            "case {case:?}: a container that never ran was never started, got \
                             {held}"
                        );
                    }
                }
            }
            Pull::Refused => {
                let Some(failed) = event_until(
                    &config,
                    case,
                    row.pod,
                    "Failed",
                    &format!("Failed to pull image \"{image}\": "),
                )
                .await
                else {
                    let recorded = pod_events(&config, case, row.pod).await;
                    panic!(
                        "case {case:?}: expected the pull the gallery refused, got {recorded:?}"
                    );
                };
                assert_eq!(
                    failed["type"],
                    json!("Warning"),
                    "case {case:?}: a refused pull is a warning, got {failed}"
                );
                assert!(
                    event_until(&config, case, row.pod, "Failed", "Error: ErrImagePull")
                        .await
                        .is_some(),
                    "case {case:?}: the container is left in the pull's own error, got {:?}",
                    pod_events(&config, case, row.pod).await
                );
                assert!(
                    event_until(
                        &config,
                        case,
                        row.pod,
                        "BackOff",
                        &format!("Back-off pulling image \"{image}\"")
                    )
                    .await
                    .is_some(),
                    "case {case:?}: the kubelet waits before pulling again, got {:?}",
                    pod_events(&config, case, row.pod).await
                );
                // A CONTAINER WITH NO IMAGE IS NOT CREATED: it waits on the pull, and no
                // digest was resolved for it.
                let read = pod_until(
                    &config,
                    case,
                    row.pod,
                    "the container to wait on the pull that was refused",
                    |read| {
                        read.body["status"]["containerStatuses"][0]["state"]["waiting"]["reason"]
                            == json!("ImagePullBackOff")
                    },
                )
                .await;
                let held = read.body["status"]["containerStatuses"][0].clone();
                assert_eq!(
                    held["imageID"],
                    json!(""),
                    "case {case:?}: no digest was resolved for it, got {held}"
                );
            }
            Pull::Undecided => {
                // Nothing here answers for that repository's releases, so no pull was made —
                // and the pod still reaches the end a pod whose program nothing performs
                // reaches, which is what says no pull is being waited on.
                let read = pod_until(
                    &config,
                    case,
                    row.pod,
                    "the pod to reach the phase it ends in",
                    |read| {
                        read.body["status"]["phase"] == json!("Succeeded")
                            || read.body["status"]["phase"] == json!("Failed")
                    },
                )
                .await;
                assert_eq!(
                    read.body["status"]["containerStatuses"][0]["imageID"],
                    json!(""),
                    "case {case:?}: no registry here resolved a digest for it, got {}",
                    read.body
                );
                for event in pod_events(&config, case, row.pod).await {
                    let message = event["message"].as_str().unwrap_or_default();
                    assert!(
                        !message.starts_with("Pulling image")
                            && !message.starts_with("Successfully pulled image")
                            && !message.starts_with("Failed to pull image"),
                        "case {case:?}: no pull was made, so none is recorded, got {event}"
                    );
                }
            }
        }
    }

    // ONE RELEASE, ONE MANIFEST: each release the mirror served resolved to a digest of its
    // own, so two channels of one repository are two images rather than one.
    for (left, right) in resolved.iter().zip(resolved.iter().skip(1)) {
        assert_ne!(
            left.1, right.1,
            "case {:?} and case {:?}: two releases resolve to two manifests, got {} twice",
            left.0, right.0, left.1
        );
    }
}
