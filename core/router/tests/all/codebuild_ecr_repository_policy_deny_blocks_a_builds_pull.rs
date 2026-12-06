// SPDX-License-Identifier: CC0-1.0

//! The ECR repository-policy boundary a CodeBuild build's own `docker pull` crosses, on the
//! emulator as the binary assembles it.
//!
//! RULE under test, in two halves that have to hold together:
//!
//! 1. Every build CodeBuild has started reaches a TERMINAL `Build$buildStatus`. The move out
//!    of `IN_PROGRESS` is owed by the clock rather than by the commands' own success, so
//!    `BatchGetBuilds` comes to report `buildComplete` true and a `StatusType` other than
//!    `IN_PROGRESS` for every build — the one whose commands all exited zero and the one whose
//!    commands were refused alike — and it reports it a provisioning span after the start, not
//!    an open-ended wait later.
//! 2. WHICH outcome a build reaches is what the policies in force decide. A repository is
//!    reached only where the policies that can allow the action do: the caller's identity-based
//!    policies and the repository's own resource-based policy. An explicit `Deny` in either
//!    overrides an `Allow` in the other, so a build whose role is granted
//!    `ecr:BatchGetImage` and `ecr:GetDownloadUrlForLayer` on every resource still cannot pull
//!    from a repository whose policy denies that role those actions, and the identical build
//!    pulls once the denying statement is gone. A pull nothing allowed leaves nothing behind,
//!    so the repository holds no image at the tag that pull would have produced and the read of
//!    that tag is refused `ImageNotFoundException`.
//!
//! Three crates have to agree for that to hold, which is why this suite lives here: IAM holds
//! the identity policy of the role a build RUNS AS, Amazon ECR holds the registry, the
//! repository policy and the images, and CodeBuild runs the build whose commands log in, push
//! and pull. It is driven through the WHOLE assembled emulator
//! (`aws_emulator_router::build_router`) over the wire each service serves, so what is asserted
//! is what each service persisted — the push and the pull are read back through Amazon ECR's own
//! reads, never out of the build record.
//!
//! The rows differ along what the rule generalises over: the statement in force on the
//! repository when the pull runs (an explicit `Deny` of the two pull actions, no repository
//! policy at all, an explicit `Allow` of the same actions to the same principal, and a `Deny`
//! that was deleted before the pull), which is the axis the decision turns on.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element reader this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// Keep this at or above the size `boot_serve.rs` uses: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// `StatusType`'s non-terminal member, which a settled build never reports
/// (`smithy_query(query="shape", shape="com.amazonaws.codebuild#StatusType")`: SUCCEEDED,
/// FAILED, FAULT, TIMED_OUT, IN_PROGRESS, STOPPED).
const IN_PROGRESS: &str = "IN_PROGRESS";

/// See [`IN_PROGRESS`]: the member a build every command of which exited zero reports.
const SUCCEEDED: &str = "SUCCEEDED";

/// See [`IN_PROGRESS`]: CodeBuild's code for an INTERNAL failure, so no phase of a build whose
/// commands merely got refused carries it.
const FAULT: &str = "FAULT";

/// The trust policy of the role a build RUNS AS: CodeBuild assumes it for the build.
const CODEBUILD_TRUST: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow",
"Principal":{"Service":"codebuild.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// Everything the role these builds run as is allowed on EVERY resource: the registry-wide
/// login, the calls a push performs and the calls a pull performs (the pushing and pulling
/// permissions the Amazon ECR User Guide lists for a repository), beside the delivery of the
/// build's own log (the service-role policy the CodeBuild User Guide publishes). The identity
/// side therefore allows the pull outright, which is what makes the repository policy the only
/// thing the differential turns on.
const ROLE_ACTIONS: [&str; 11] = [
    "ecr:GetAuthorizationToken",
    "ecr:BatchCheckLayerAvailability",
    "ecr:InitiateLayerUpload",
    "ecr:UploadLayerPart",
    "ecr:CompleteLayerUpload",
    "ecr:PutImage",
    "ecr:BatchGetImage",
    "ecr:GetDownloadUrlForLayer",
    "logs:CreateLogGroup",
    "logs:CreateLogStream",
    "logs:PutLogEvents",
];

/// The two repository-scoped actions a `docker pull` performs — the manifest it starts from and
/// the layers that manifest names — which the repository policies below name.
const PULL_ACTIONS: [&str; 2] = ["ecr:BatchGetImage", "ecr:GetDownloadUrlForLayer"];

/// The tag the seed build pushes, which the pull build then fetches.
const BASE_TAG: &str = "base";

/// The tag a build that pulled successfully pushes back: what the registry holds at it is what
/// says whether the pull was allowed.
const VERIFIED_TAG: &str = "pull-verified";

/// The project whose buildspec logs in, builds a tiny image and pushes it.
const SEED_PROJECT: &str = "ecr-policy-seed";

/// The project whose buildspec logs in, pulls the seeded tag and pushes it back re-tagged.
const PULL_PROJECT: &str = "ecr-policy-pull";

/// The role both projects run as.
const ROLE_NAME: &str = "ecr-policy-build";

/// How long a wait for a clock-owed move may take before the suite calls it stalled, and how
/// long it leaves before looking again. Generous on purpose: the wait ends on the CONDITION,
/// and the deadline is only there so a move that never happens fails the test instead of
/// hanging it.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// One awsJson1_1 call to the service `signing_name` serves, answered with the HTTP status and
/// the parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
                 /aws4_request, SignedHeaders=host;x-amz-target, Signature=abc"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let decoded: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, decoded)
}

/// One CodeBuild call that has to succeed.
async fn codebuild_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = rpc(router, "codebuild", "CodeBuild_20161006", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: codebuild {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One Amazon ECR call, answered with the HTTP status and the parsed body.
async fn ecr(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(
        router,
        "ecr",
        "AmazonEC2ContainerRegistry_V20150921",
        operation,
        body,
    )
    .await
}

/// One Amazon ECR call that has to succeed.
async fn ecr_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = ecr(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ecr {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One awsQuery call to IAM, answered with the HTTP status and the XML body.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Create the role both projects run as and answer its ARN — through IAM's own API, so the
/// permissions the other two services read are the ones IAM persisted.
async fn build_role(router: &MultiServiceRouter) -> String {
    let (status, created) = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", ROLE_NAME),
            ("AssumeRolePolicyDocument", CODEBUILD_TRUST),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateRole: expected the role to be persisted, got {status}: {created}"
    );
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": "Allow", "Action": ROLE_ACTIONS, "Resource": "*"}],
    })
    .to_string();
    let (status, attached) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", ROLE_NAME),
            ("PolicyName", "ecr-and-logs"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "PutRolePolicy: expected the policy to be persisted, got {status}: {attached}"
    );
    opt_element(&created, "Arn").unwrap_or_else(|| panic!("no <Arn> in {created}"))
}

/// The buildspec of the SEED build: it logs in to the registry with the password Amazon ECR
/// issues, composes a tiny image and pushes it under [`BASE_TAG`].
fn seed_buildspec() -> String {
    [
        "version: 0.2",
        "phases:",
        "  pre_build:",
        "    commands:",
        "      - 'printf \"FROM scratch\\nCMD [\\\"/app\\\"]\\n\" > Dockerfile'",
        "      - 'aws ecr get-login-password --region $AWS_DEFAULT_REGION | docker login \
         --username AWS --password-stdin $REPO_URI'",
        "  build:",
        "    commands:",
        "      - 'docker build -t \"$REPO_URI:base\" .'",
        "  post_build:",
        "    commands:",
        "      - 'docker push \"$REPO_URI:base\"'",
        "",
    ]
    .join("\n")
}

/// The buildspec of the PULL build: it logs in, pulls the seeded tag and — only if that pull
/// succeeded — re-tags the pulled image [`VERIFIED_TAG`] and pushes it back, so what the
/// registry holds afterwards says whether the pull was allowed.
fn pull_buildspec() -> String {
    [
        "version: 0.2",
        "phases:",
        "  pre_build:",
        "    commands:",
        "      - 'aws ecr get-login-password --region $AWS_DEFAULT_REGION | docker login \
         --username AWS --password-stdin $REPO_URI'",
        "  build:",
        "    commands:",
        "      - 'docker pull \"$REPO_URI:base\"'",
        "  post_build:",
        "    commands:",
        "      - 'docker tag \"$REPO_URI:base\" \"$REPO_URI:pull-verified\"'",
        "      - 'docker push \"$REPO_URI:pull-verified\"'",
        "",
    ]
    .join("\n")
}

/// Look again at one build until the transition the clock owes it has been materialised, and
/// answer the settled record `BatchGetBuilds` reports.
async fn settled_build(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let read = codebuild_ok(router, case, "BatchGetBuilds", &json!({"ids": [id]})).await;
        let build = read["builds"][0].clone();
        if build["buildComplete"] == json!(true) {
            return build;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: every build CodeBuild starts reaches a terminal buildStatus, so the \
             build {id} must settle, last read {build}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Start one build of `project` against `repository_uri` and answer the settled record.
async fn run_build(
    router: &MultiServiceRouter,
    case: &str,
    project: &str,
    repository_uri: &str,
) -> Value {
    let started = codebuild_ok(
        router,
        case,
        "StartBuild",
        &json!({
            "projectName": project,
            "environmentVariablesOverride": [
                {"name": "REPO_URI", "value": repository_uri, "type": "PLAINTEXT"},
            ],
        }),
    )
    .await;
    assert_eq!(
        started["build"]["buildStatus"].as_str(),
        Some(IN_PROGRESS),
        "case {case:?}: the start answers a build that is under way, got {started}"
    );
    let id = started["build"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the start reports a build id, got {started}"))
        .to_string();
    let build = settled_build(router, case, &id).await;
    assert_ne!(
        build["buildStatus"].as_str(),
        Some(FAULT),
        "case {case:?}: FAULT is CodeBuild's code for an internal failure, which nothing in a \
         well-formed build is, got {build}"
    );
    build
}

/// What Amazon ECR's own read of one `imageTag` of `repository` answers: the HTTP status, the
/// error code when it refused, and the message it carried.
async fn read_tag(
    router: &MultiServiceRouter,
    repository: &str,
    tag: &str,
) -> (u16, String, String, Value) {
    let (status, read) = ecr(
        router,
        "DescribeImages",
        &json!({"repositoryName": repository, "imageIds": [{"imageTag": tag}]}),
    )
    .await;
    let code = read["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = read["message"]
        .as_str()
        .or_else(|| read["Message"].as_str())
        .unwrap_or_default()
        .to_string();
    (status, code, message, read)
}

/// One row of the differential: the repository, the statement in force on it when the pull
/// build runs, and whether that pull must be allowed.
struct Row {
    case: &'static str,
    repository: &'static str,
    /// `Some(effect)` for a repository policy naming the build role as the principal of
    /// `effect` on the two pull actions, and `None` for a repository carrying no policy at all.
    effect: Option<&'static str>,
    /// Whether that document is DELETED again before the pull build runs.
    deleted_again: bool,
    pull_allowed: bool,
}

const ROWS: [Row; 4] = [
    Row {
        case: "an explicit Deny for the build role on the pull actions, against an identity \
               policy that allows them on every resource",
        repository: "deny-pull",
        effect: Some("Deny"),
        deleted_again: false,
        pull_allowed: false,
    },
    Row {
        case: "the paired repository carrying no repository policy at all: the positive control",
        repository: "allow-pull",
        effect: None,
        deleted_again: false,
        pull_allowed: true,
    },
    Row {
        case: "a repository policy that Allows the same principal the same actions",
        repository: "explicit-allow-pull",
        effect: Some("Allow"),
        deleted_again: false,
        pull_allowed: true,
    },
    Row {
        case: "the denied repository once its Deny statement has been deleted again",
        repository: "deny-then-deleted",
        effect: Some("Deny"),
        deleted_again: true,
        pull_allowed: true,
    },
];

/// RULE: every build CodeBuild starts settles on a terminal `buildStatus`, and a repository
/// policy's explicit `Deny` overrides the identity policy's `Allow` — so the pull build against
/// a denied repository ends non-`SUCCEEDED` and leaves no `pull-verified` image there (the read
/// of that tag is refused `ImageNotFoundException`), while the identical pull against a
/// repository nothing denies succeeds and leaves one. Deleting the `Deny` restores that pull.
#[test]
fn a_repository_policy_deny_decides_a_builds_pull_and_every_build_settles() {
    std::thread::Builder::new()
        .name("codebuild-ecr-repository-policy".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                // The IO and TIME drivers the services' background work needs.
                .enable_all()
                .build()
                .expect("build a runtime");
            runtime.block_on(drive_the_differential());
        })
        .expect("spawn the differential's thread")
        .join()
        .expect("the repository-policy differential must hold");
}

/// The differential itself, over the whole assembled emulator.
async fn drive_the_differential() {
    let engine: Arc<aws_emulator_router::InMemoryEngine> =
        Arc::new(aws_emulator_router::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // Signature verification belongs to the emulator and not to this check: these cases are
    // about what each request is ANSWERED with.
    router.set_request_authentication(false);

    let suite = "the suite's own records";
    let role = build_role(&router).await;

    // One project pushes the seed image and one pulls it back: both `NO_SOURCE` builds in a
    // privileged environment, which is what lets their commands reach a container daemon.
    for (project, buildspec) in [
        (SEED_PROJECT, seed_buildspec()),
        (PULL_PROJECT, pull_buildspec()),
    ] {
        codebuild_ok(
            &router,
            suite,
            "CreateProject",
            &json!({
                "name": project,
                "serviceRole": role,
                "source": {"type": "NO_SOURCE", "buildspec": buildspec},
                "artifacts": {"type": "NO_ARTIFACTS"},
                "environment": {
                    "type": "LINUX_CONTAINER",
                    "image": "aws/codebuild/standard:7.0",
                    "computeType": "BUILD_GENERAL1_SMALL",
                    "privilegedMode": true,
                },
            }),
        )
        .await;
    }

    for row in &ROWS {
        let case = row.case;
        let created = ecr_ok(
            &router,
            case,
            "CreateRepository",
            &json!({"repositoryName": row.repository}),
        )
        .await;
        let uri = created["repository"]["repositoryUri"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reports a repositoryUri"))
            .to_string();
        let registry_id = created["repository"]["registryId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reports a registryId"))
            .to_string();

        // The SEED push, which every row needs: it runs before any repository policy is in
        // force, so the differential below is about the PULL alone.
        let seed = run_build(&router, case, SEED_PROJECT, &uri).await;
        assert_eq!(
            seed["buildStatus"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: nothing withholds the seed push, so every command of it exited zero, \
             got {seed}"
        );
        let (status, _code, _message, read) = read_tag(&router, row.repository, BASE_TAG).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the seed build's push leaves the {BASE_TAG} image in the registry, \
             got {status} with {read}"
        );

        if let Some(effect) = row.effect {
            let document = json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Sid": "PullBoundaryForTheBuildRole",
                    "Effect": effect,
                    "Principal": {"AWS": role.clone()},
                    "Action": PULL_ACTIONS,
                }],
            })
            .to_string();
            ecr_ok(
                &router,
                case,
                "SetRepositoryPolicy",
                &json!({"repositoryName": row.repository, "policyText": document}),
            )
            .await;
            if row.deleted_again {
                ecr_ok(
                    &router,
                    case,
                    "DeleteRepositoryPolicy",
                    &json!({"repositoryName": row.repository}),
                )
                .await;
            }
        }

        let pull = run_build(&router, case, PULL_PROJECT, &uri).await;
        let (status, code, message, read) = read_tag(&router, row.repository, VERIFIED_TAG).await;
        if row.pull_allowed {
            assert_eq!(
                pull["buildStatus"].as_str(),
                Some(SUCCEEDED),
                "case {case:?}: no statement in force withholds this pull, so every command of \
                 the build exited zero, got {pull}"
            );
            assert_eq!(
                status, 200,
                "case {case:?}: the pull succeeded, so the registry holds the {VERIFIED_TAG} \
                 image the build pushed back, got {status} with {read}"
            );
            let tags = read["imageDetails"][0]["imageTags"].clone();
            assert!(
                tags.as_array()
                    .is_some_and(|list| list.iter().any(|tag| tag == VERIFIED_TAG)),
                "case {case:?}: the image the registry holds is the one addressed by \
                 {VERIFIED_TAG}, got {read}"
            );
        } else {
            assert_ne!(
                pull["buildStatus"].as_str(),
                Some(SUCCEEDED),
                "case {case:?}: an explicit Deny overrides the identity policy's Allow, so the \
                 pull build cannot succeed, got {pull}"
            );
            // Nothing was pulled, so nothing was pushed back: the read of the tag the pull would
            // have produced is refused, in the wording Amazon ECR states a resource held inside
            // a repository is missing in — the identifier as the REQUEST sent it, with the
            // member it carried none of rendered `null`.
            assert_eq!(
                (status, code.as_str()),
                (400, "ImageNotFoundException"),
                "case {case:?}: the absent {VERIFIED_TAG} tag is refused ImageNotFoundException, \
                 got {status} with {read}"
            );
            assert_eq!(
                message,
                format!(
                    "The image with imageId {{imageDigest:'null', imageTag:'{VERIFIED_TAG}'}} \
                     does not exist within the repository with name '{}' in the registry with \
                     id '{registry_id}'",
                    row.repository
                ),
                "case {case:?}: the refusal states the identifier the request named the image \
                 by, the repository and the registry, got {read}"
            );
        }
    }
}
