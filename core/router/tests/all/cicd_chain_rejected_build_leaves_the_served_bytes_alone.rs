// SPDX-License-Identifier: CC0-1.0

//! What the client of the container CI/CD chain is SERVED while a build the deployment circuit
//! breaker rejects is rolled out, and what the registry reports of the bytes each build pushed.
//!
//! RULE under test: **a rollout that never reaches a steady state changes nothing a client
//! observes — the address the load balancer published keeps answering, at EVERY observation
//! from before that rollout starts until after it has ended, with the bytes of the image of the
//! last revision that completed — and every image the chain pushed is reported by the registry
//! with the content it holds for it: a `sha256:` manifest digest and the total of the bytes of
//! the distinct blobs that manifest names.** `DeploymentCircuitBreaker$rollback` is what
//! decides where a failed rollout leaves the service ("the service is rolled back to the last
//! deployment that completed successfully") and `Deployment$rolloutState` `FAILED` carries why
//! in `rolloutStateReason` ("the current status. For example, the circuit breaker detected a
//! failure"); `ImageDetail$imageSizeInBytes` is "the size, in bytes, of the image in the
//! repository", which is the content the push uploaded and not the manifest document that
//! names it.
//!
//! Those two together are the SAFETY property of this topology: a bad build is rejected, and a
//! client in front of the load balancer is served the previous build's bytes throughout —
//! never a connection the rejected revision's container would not answer, and never a gap
//! while the breaker makes up its mind. `pub` elsewhere, the sibling suite
//! [`crate::cicd_chain_rollout_settles_on_its_built_image`] owns the fixture and the rule that
//! each step of the chain SETTLES (and that the published address tracks the newest build that
//! completed); this suite adds what a client sees DURING the step that does not, so neither
//! suite holds a second copy of the chain's resources.
//!
//! The rows differ along what the rule generalises over: the tag each build pushes, the length
//! of the body it bakes into its image (so the two images differ in content and in the bytes
//! the registry reports for them), whether the revision pinned to that image serves and passes
//! the probe it declares, and the terminal `Deployment$rolloutState` its rollout is therefore
//! owed.

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The chain's own fixtures belong to the suite that owns them, whose header invites a suite
// measuring another rule of the chain to call these rather than keeping a second copy.
use crate::cicd_chain_rollout_settles_on_its_built_image::{
    codebuild_ok, create_service, deployment_of, describe_service, ecr_ok, emulator,
    register_pinned_revision, role_allowing, rpc_ok, served_document, settled_build, settled_on,
    settled_rollout, BUILDSPEC, BUILD_ACTIONS, BUILD_LOG_GROUP, CODEBUILD_TRUST, DEADLINE,
    DOCKERFILE, ECS_TASKS_TRUST, FAILING_PROBE, IN_PROGRESS, MARKER, OK, PASSING_PROBE, POLL,
    PORT, PROJECT, PULL_ACTIONS, REPOSITORY, ROLLOUT_COMPLETED, ROLLOUT_FAILED, SUCCEEDED,
};
// The topology the chain ends in is that suite's, whose header invites the same.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    ecs_ok, front_door, get, health, seed_network, CLUSTER, HEALTHY,
};

/// One build of the chain and the rollout of the image it pushed.
struct Build {
    case: &'static str,
    /// The tag the build's own `docker push` addresses.
    tag: &'static str,
    /// The body the build bakes into its image, which the revision pinned to it serves. Of its
    /// own length per row, so the two images differ in the content the registry holds.
    body: &'static str,
    /// Whether the revision's container serves the document it wrote.
    serves: bool,
    /// The probe that revision declares for its container.
    probe: &'static str,
    /// The terminal `Deployment$rolloutState` the rollout of that revision is owed.
    terminal: &'static str,
}

const BUILDS: [Build; 2] = [
    Build {
        case: "the build in service: its container serves what it baked and passes its probe",
        tag: "accepted",
        body: "in-service",
        serves: true,
        probe: PASSING_PROBE,
        terminal: ROLLOUT_COMPLETED,
    },
    Build {
        case: "the rejected build: its container serves nothing and never passes its probe",
        tag: "rejected-by-the-breaker",
        body: "rejected-and-never-in-service",
        serves: false,
        probe: FAILING_PROBE,
        terminal: ROLLOUT_FAILED,
    },
];

/// How many of the chain's own blobs ONE image carries, which the reading below is held to:
/// its configuration and its filesystem layers.
const MAX_BLOBS_PER_IMAGE: usize = 32;

/// What the registry holds for the image `tag` names: the digest it resolves the tag to, the
/// `imageSizeInBytes` it reports, and the total of the DISTINCT blobs the stored manifest names
/// — its configuration and each filesystem layer, a blob named twice counted once.
///
/// Read through the registry's OWN two reads, never out of the build record: `DescribeImages`
/// for what it reports, `BatchGetImage` for the manifest the push stored, so what is compared
/// is the registry's account of the content against the content the manifest names.
async fn pushed_image(
    router: &MultiServiceRouter,
    case: &str,
    tag: &str,
) -> (String, i64, Option<i64>) {
    let described = ecr_ok(
        router,
        case,
        "DescribeImages",
        &json!({
            "repositoryName": REPOSITORY,
            "imageIds": [{ "imageTag": tag }],
        }),
    )
    .await;
    let detail = described["imageDetails"][0].clone();
    let digest = detail["imageDigest"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the registry resolves the pushed tag {tag:?}, got {described}")
        })
        .to_string();
    let reported = detail["imageSizeInBytes"].as_i64().unwrap_or_else(|| {
        panic!("case {case:?}: the registry reports the image's own size, got {detail}")
    });

    let pulled = ecr_ok(
        router,
        case,
        "BatchGetImage",
        &json!({
            "repositoryName": REPOSITORY,
            "imageIds": [{ "imageTag": tag }],
        }),
    )
    .await;
    let manifest = pulled["images"][0]["imageManifest"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the push stored a manifest, got {pulled}"))
        .to_string();
    let document: Value = serde_json::from_str(&manifest).unwrap_or_else(|_| {
        panic!("case {case:?}: the stored manifest is a document, got {manifest}")
    });
    // Every descriptor the manifest names: its configuration, then each filesystem layer. Both
    // are content the REPOSITORY holds for the image, which is what the member is the size of —
    // `ImageDetail$imageSizeInBytes` is "The size, in bytes, of the image in the repository"
    // (`smithy_query(query="shape", shape="com.amazonaws.ecr#ImageDetail")`), never the size of
    // the manifest document that names them.
    let descriptors: Vec<Value> = std::iter::once(document["config"].clone())
        .chain(document["layers"].as_array().cloned().unwrap_or_default())
        .collect();
    assert!(
        descriptors.len() <= MAX_BLOBS_PER_IMAGE,
        "case {case:?}: the chain's images carry at most {MAX_BLOBS_PER_IMAGE} blobs, this one \
         names {}",
        descriptors.len()
    );
    // Keyed by digest, so a blob the manifest names twice is counted once.
    let mut blobs: BTreeMap<String, i64> = BTreeMap::new();
    for descriptor in descriptors {
        match (descriptor["digest"].as_str(), descriptor["size"].as_i64()) {
            (Some(blob), Some(size)) => {
                blobs.insert(blob.to_string(), size);
            }
            // A descriptor the manifest states no size for is one no total can be computed
            // from, which the comparison below reports as unknown rather than as zero.
            _ => return (digest, reported, None),
        }
    }
    let total = blobs.values().copied().sum();
    (digest, reported, Some(total))
}

/// Look again at the rollout of `revision` until its `rolloutState` is TERMINAL, answering that
/// deployment, the state it reached and how many times it was looked at — and, at EVERY look,
/// assert that the address the load balancer published is still answering `document`.
///
/// The wait ends on the CONDITION, never on a clock: the deadline is here only so a rollout
/// that never settles FAILS the row instead of hanging it.
async fn rollout_watched_from_the_front_door(
    router: &MultiServiceRouter,
    case: &str,
    service_name: &str,
    revision: &str,
    dns_name: &str,
    document: &str,
) -> (Value, String, usize) {
    let deadline = Instant::now() + DEADLINE;
    let mut observations = 0_usize;
    loop {
        let answered = get(router, dns_name, "/").await;
        observations += 1;
        assert!(
            answered.status == OK && answered.body.trim() == document,
            "case {case:?}: observation {observations}, with the rollout of {revision} under \
             way: expected the published address to answer {OK} with {document:?}, it answered \
             {} with {:?}",
            answered.status,
            answered.body
        );
        let service = describe_service(router, case, service_name).await;
        if let Some(deployment) = deployment_of(&service, revision) {
            let state = deployment["rolloutState"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if state == ROLLOUT_COMPLETED || state == ROLLOUT_FAILED {
                return (deployment, state, observations);
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the rollout of {revision} to leave {IN_PROGRESS} for \
             {ROLLOUT_COMPLETED} or {ROLLOUT_FAILED}, the service last reported {service}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// RULE: a rollout the deployment circuit breaker rejects changes nothing a client observes —
/// the published address answers the bytes of the last revision that completed at every
/// observation while that rollout runs and after it has been rolled back — and the registry
/// reports every pushed image with the content it holds for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_build_never_interrupts_the_bytes_the_front_door_serves() {
    let router = emulator();
    let setup = "the chain's own resources";
    let network = seed_network(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;

    let created = ecr_ok(
        &router,
        setup,
        "CreateRepository",
        &json!({ "repositoryName": REPOSITORY }),
    )
    .await;
    let repository_uri = created["repository"]["repositoryUri"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {setup:?}: the create reports a repositoryUri, got {created}")
        })
        .to_string();
    let registry = repository_uri
        .split('/')
        .next()
        .unwrap_or(&repository_uri)
        .to_string();

    let build_role =
        role_allowing(&router, "cicd-bytes-build", CODEBUILD_TRUST, &BUILD_ACTIONS).await;
    let execution_role =
        role_allowing(&router, "cicd-bytes-task", ECS_TASKS_TRUST, &PULL_ACTIONS).await;
    rpc_ok(
        &router,
        setup,
        "logs",
        "Logs_20140328",
        "CreateLogGroup",
        &json!({ "logGroupName": BUILD_LOG_GROUP }),
    )
    .await;
    codebuild_ok(
        &router,
        setup,
        "CreateProject",
        &json!({
            "name": PROJECT,
            "serviceRole": build_role,
            "source": { "type": "NO_SOURCE", "buildspec": BUILDSPEC },
            "artifacts": { "type": "NO_ARTIFACTS" },
            "environment": {
                "type": "LINUX_CONTAINER",
                "image": "aws/codebuild/amazonlinux2-x86_64-standard:5.0",
                "computeType": "BUILD_GENERAL1_SMALL",
                "privilegedMode": true,
            },
            "logsConfig": { "cloudWatchLogs": {
                "status": "ENABLED",
                "groupName": BUILD_LOG_GROUP,
            }},
        }),
    )
    .await;
    let (group, dns_name) =
        front_door(&router, &network, setup, "cicd-bytes", "cicd-bytes-lb", PORT).await;

    let service_name = "cicdbytessvc";
    // What the client is being served now, and by which revision: the rollout the breaker
    // rejects has to leave both exactly as they are.
    let mut in_service: Option<(String, String)> = None;
    // The bytes the registry reported per build, so the rows are shown to differ in content.
    let mut sizes: Vec<i64> = Vec::new();

    for (index, row) in BUILDS.iter().enumerate() {
        let case = row.case;

        // The build. Its own commands push the image the rest of the row pins.
        let started = codebuild_ok(
            &router,
            case,
            "StartBuild",
            &json!({
                "projectName": PROJECT,
                "environmentVariablesOverride": [
                    { "name": "REGISTRY", "value": registry, "type": "PLAINTEXT" },
                    { "name": "REPO_URI", "value": repository_uri, "type": "PLAINTEXT" },
                    { "name": "IMAGE_TAG", "value": row.tag, "type": "PLAINTEXT" },
                    {
                        "name": "BODY",
                        "value": format!("{MARKER} {}", row.body),
                        "type": "PLAINTEXT",
                    },
                    {
                        "name": "DOCKERFILE_B64",
                        "value": aws_smithy_types::base64::encode(DOCKERFILE),
                        "type": "PLAINTEXT",
                    },
                ],
            }),
        )
        .await;
        assert_eq!(
            started["build"]["buildStatus"].as_str(),
            Some(IN_PROGRESS),
            "case {case:?}: the start answers a build that is under way, got {started}"
        );
        let build_id = started["build"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the start reports a build id, got {started}"))
            .to_string();
        let build = settled_build(&router, case, &build_id).await;
        assert_eq!(
            build["buildStatus"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: every command of the build exited zero, so the build {SUCCEEDED}, \
             got {build}"
        );

        // What the REGISTRY holds for the push, read through its own two reads.
        let (digest, reported, named) = pushed_image(&router, case, row.tag).await;
        assert!(
            digest.starts_with("sha256:"),
            "case {case:?}: an image is addressed by the digest of its manifest, got {digest:?}"
        );
        assert!(
            reported > 0,
            "case {case:?}: the push uploaded the image's blobs, so the registry reports their \
             bytes, got {reported}"
        );
        assert_eq!(
            Some(reported),
            named,
            "case {case:?}: the size reported for the image is the total of the distinct blobs \
             its manifest names, which came to {named:?}"
        );
        sizes.push(reported);

        // The revision pinned to that digest, and the rollout of it.
        let document = format!("{MARKER} {} {build_id}", row.body);
        let revision = register_pinned_revision(
            &router,
            case,
            &format!("{repository_uri}@{digest}"),
            &execution_role,
            &document,
            row.serves,
            row.probe,
        )
        .await;

        if index == 0 {
            create_service(&router, &network, service_name, &revision, &group).await;
            let (deployment, state) = settled_rollout(&router, case, service_name, &revision).await;
            assert_eq!(
                state, row.terminal,
                "case {case:?}: expected the rollout to end at {}, got {deployment}",
                row.terminal
            );
            served_document(&router, case, &dns_name, &document).await;
            in_service = Some((revision, document));
            continue;
        }

        // The rollout nothing can make healthy, watched from the front door: the bytes the
        // client is served are the ones it was being served before it started, at every
        // observation, and they are still those when the breaker has had its say.
        let (serving_revision, serving_document) = in_service
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: a rollout completed before this one"));
        ecs_ok(
            &router,
            "UpdateService",
            json!({
                "cluster": CLUSTER,
                "service": service_name,
                "taskDefinition": revision,
            }),
        )
        .await;
        let (deployment, state, observations) = rollout_watched_from_the_front_door(
            &router,
            case,
            service_name,
            &revision,
            &dns_name,
            &serving_document,
        )
        .await;
        assert_eq!(
            state, row.terminal,
            "case {case:?}: expected the rollout to end at {}, got {deployment}",
            row.terminal
        );
        assert!(
            observations > 1,
            "case {case:?}: a rollout is not over at the call that starts it, so the client is \
             served while it runs; the front door was observed {observations} time(s)"
        );
        let reason = deployment["rolloutStateReason"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            reason.to_lowercase().contains("circuit breaker"),
            "case {case:?}: a rollout the breaker failed reports the breaker as the reason, got \
             {reason:?}"
        );

        // The service is back on the revision that completed, the group has a target serving
        // again, and the client is still being served that revision's bytes.
        settled_on(&router, case, service_name, &serving_revision).await;
        served_document(&router, case, &dns_name, &serving_document).await;
        let reported_health = health(&router, &group).await;
        assert!(
            reported_health.iter().any(|(_, state)| state == HEALTHY),
            "case {case:?}: the rolled-back revision's task is in service, so the group reports \
             a {HEALTHY} registration, got {reported_health:?}"
        );
    }

    // Each build baked a body of its own length into its image, so the registry's own account
    // of the content differs per build — which is what makes a rollout "by digest" name one
    // build's image rather than whatever the tag last pointed at.
    assert!(
        sizes.len() == BUILDS.len() && sizes[0] != sizes[1],
        "expected the registry to report each build's own content, got {sizes:?}"
    );
}
