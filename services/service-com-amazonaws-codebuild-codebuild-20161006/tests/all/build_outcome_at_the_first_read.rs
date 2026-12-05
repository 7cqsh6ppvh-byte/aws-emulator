// SPDX-License-Identifier: CC0-1.0

//! WHEN what a build came to may be read: the answer the FIRST `BatchGetBuilds` after the
//! start gives.
//!
//! RULE under test: a build is reported as RUNNING before it is reported as finished. Every
//! build CodeBuild mints walks `SUBMITTED`, `QUEUED` and `PROVISIONING` before the first
//! command of its buildspec runs, so the first independent read of a build that has just
//! been started reports `buildStatus` `IN_PROGRESS` with `buildComplete` false and a
//! `currentPhase` before the terminal marker — whatever that build's own commands state they
//! take, and whether they will succeed or fail. Its outcome becomes readable once the clock
//! owes it: the span its environment is provisioned in, plus the time its own commands state
//! they take. `StartBuild`'s own answer is that same transient state: AWS answers a started
//! build `IN_PROGRESS`.
//!
//! Why it is a rule and not a preference: a client acts on a build it started — it attaches
//! to the build's logs once the build is running, counts the builds a project has in flight,
//! or stops the build it just started — and every one of those reads the build back first. A
//! build that is already terminal on that read is indistinguishable from a synchronous call,
//! so nothing a client waits for ever happens.
//!
//! The second half of the suite is the behaviour that wait hides: the authorization
//! differential a container build carries, driven exactly as a client drives it and read
//! back through `BatchGetBuilds` until the build reports itself complete. Amazon ECR holds
//! the repositories and the policy each of them shares itself with, IAM holds the build
//! role's own documents, CloudWatch Logs holds what the build reported and CodeBuild runs
//! the builds, so the four are mounted on ONE engine; what the registry holds afterwards is
//! read through Amazon ECR's own reads, never out of the build record.
//!
//! The rows differ along what the rule generalises over: the time a build's commands state
//! (none declared at all, a command that states none, a command that states minutes, a time
//! named by a start-time override), what such a build comes to (an outcome of either kind),
//! and — for the differential — whether the repository the pull addresses denies the build's
//! role, whether that deny was taken away again, and a repository nothing ever denied.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::build_log_delivery::{
    buildspec, codebuild, delivered_messages, project_body, role_stating, LOG_ACTIONS,
};
use super::ecr_repository_policy_authorizes_a_build::{
    described_image, ecr_ok, emulator, image_not_found_message, image_tags,
    privileged_environment, repository_arn, UNSET_IDENTIFIER_MEMBER,
};
use super::project_build_lifecycle::{assert_in_flight, buildspec_taking, SETTLE_DEADLINE};

/// How long a wait below leaves before it looks again. The wait itself ends on the
/// CONDITION, under the crate's own generous [`SETTLE_DEADLINE`], which is there only so a
/// build that never settles fails the test instead of hanging it.
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// The `StatusType` a started build carries, which is what `StartBuild` answers
/// (`smithy_query(query="shape",shape="StatusType")`: SUCCEEDED, FAILED, FAULT, TIMED_OUT,
/// IN_PROGRESS, STOPPED).
const IN_PROGRESS: &str = "IN_PROGRESS";

/// See [`IN_PROGRESS`].
const SUCCEEDED: &str = "SUCCEEDED";

/// See [`IN_PROGRESS`].
const FAILED: &str = "FAILED";

/// Start a build of `project` with `overrides` merged into the request, assert the answer
/// AWS gives a started build, and hand back the id it was minted under.
async fn started(
    router: &MultiServiceRouter,
    case: &str,
    project: &str,
    overrides: Value,
) -> String {
    let mut body = json!({"projectName": project});
    if let (Value::Object(target), Value::Object(members)) = (&mut body, overrides) {
        target.extend(members);
    }
    let answer = codebuild(router, case, "StartBuild", &body).await;
    let build = &answer["build"];
    assert_eq!(
        (
            build["buildStatus"].as_str(),
            build["buildComplete"].as_bool()
        ),
        (Some(IN_PROGRESS), Some(false)),
        "case {case:?}: StartBuild answers a started build {IN_PROGRESS} and not complete, \
         got {answer}"
    );
    build["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the start must report a build id, got {answer}"))
        .to_string()
}

/// Read the build `id` ONCE — the first read a client makes after starting it.
async fn read_once(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let answer = codebuild(router, case, "BatchGetBuilds", &json!({"ids": [id]})).await;
    answer["builds"][0].clone()
}

/// Look again at the build `id` until it reports itself complete, and answer that record.
async fn read_until_complete(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let build = read_once(router, case, id).await;
        if build["buildComplete"] == json!(true) {
            return build;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case {case:?}: the build {id} must reach its outcome, last read {build}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One row of the first-read table.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The buildspec the row's project carries.
    project_buildspec: String,
    /// The `StartBuild` members the row sends beside the project name.
    overrides: Value,
    /// The `buildStatus` the build comes to rest in.
    outcome: &'static str,
}

/// RULE: the first independent read of a build that has just been started reports it still
/// running — its environment is provisioned before any command of it runs — and the build
/// then comes to rest in what its OWN commands came to.
#[tokio::test]
async fn the_first_read_of_a_build_reports_a_build_still_running() {
    let router = emulator();
    let role = role_stating(
        &router,
        "codebuild-first-read",
        json!([{"Effect": "Allow", "Action": LOG_ACTIONS, "Resource": "*"}]),
    )
    .await;

    let rows: Vec<Row> = vec![
        Row {
            case: "a project whose buildspec declares no command at all",
            project_buildspec: "version: 0.2".to_string(),
            overrides: json!({}),
            outcome: SUCCEEDED,
        },
        Row {
            case: "a command that states no time",
            project_buildspec: buildspec(&["echo nothing to wait for"]),
            overrides: json!({}),
            outcome: SUCCEEDED,
        },
        Row {
            case: "a command that states no time and fails",
            project_buildspec: buildspec(&["cat /no/such/file"]),
            overrides: json!({}),
            outcome: FAILED,
        },
        Row {
            case: "a command that states two minutes",
            project_buildspec: buildspec_taking(120),
            overrides: json!({}),
            outcome: SUCCEEDED,
        },
        Row {
            case: "a start-time override whose command states two minutes",
            project_buildspec: "version: 0.2".to_string(),
            overrides: json!({"buildspecOverride": buildspec_taking(120)}),
            outcome: SUCCEEDED,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let project = format!("first-read-proj-{index}");
        codebuild(
            &router,
            case,
            "CreateProject",
            &project_body(&project, &role, &row.project_buildspec, json!({})),
        )
        .await;

        let id = started(&router, case, &project, row.overrides.clone()).await;
        // The read a client makes straight after the start, through the service's own
        // reporting operation rather than out of the start's answer: the build is still
        // being provisioned, whatever its commands state they take.
        let first = read_once(&router, case, &id).await;
        assert_in_flight(case, "the first read after the start", &first);

        // And the build comes to rest in its own outcome — a build the clock has settled is
        // not run a second time by the next read.
        let settled = read_until_complete(&router, case, &id).await;
        assert_eq!(
            settled["buildStatus"],
            json!(row.outcome),
            "case {case:?}: expected the build to come to rest {}, got {settled}",
            row.outcome
        );
        let reread = read_once(&router, case, &id).await;
        assert_eq!(
            reread, settled,
            "case {case:?}: a build that reached its outcome reports the same record on \
             every later read, got {reread}"
        );
    }
}

/// The actions the Amazon ECR User Guide lists for pushing to and pulling from a
/// repository, beside the registry-wide login a transfer presents.
const REGISTRY_ACTIONS: [&str; 8] = [
    "ecr:GetAuthorizationToken",
    "ecr:BatchCheckLayerAvailability",
    "ecr:InitiateLayerUpload",
    "ecr:UploadLayerPart",
    "ecr:CompleteLayerUpload",
    "ecr:PutImage",
    "ecr:BatchGetImage",
    "ecr:GetDownloadUrlForLayer",
];

/// The actions a `docker pull` performs on the repository it addresses (the pulling
/// permissions the Amazon ECR User Guide lists), which are the actions a repository policy
/// withholds a pull by.
const PULL_ACTIONS: [&str; 2] = ["ecr:BatchGetImage", "ecr:GetDownloadUrlForLayer"];

/// The action a pull performs FIRST against the repository it addresses, so the action a
/// refusal of the pull names.
const FIRST_PULL_ACTION: &str = "ecr:BatchGetImage";

/// The tag the seed build pushes, and the one the pull build delivers if it may pull.
const BASE_TAG: &str = "base";

/// See [`BASE_TAG`].
const VERIFIED_TAG: &str = "pull-verified";

/// Create the repository `name` and answer the `repositoryUri` Amazon ECR PUBLISHES for it,
/// which is the address a client points its build at.
///
/// `pub(crate)` with [`registry_host_of`]: the suite that drives a settling call this service
/// stops serving (`super::abandoned_settling_call_leaves_the_run_owed`) points its builds at a
/// repository the same way, so both address the registry through this one harness.
pub(crate) async fn created_repository(router: &MultiServiceRouter, name: &str) -> String {
    let created = ecr_ok(
        router,
        name,
        "CreateRepository",
        &json!({"repositoryName": name}),
    )
    .await;
    created["repository"]["repositoryUri"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateRepository {name:?}: no repositoryUri in {created}"))
        .to_string()
}

/// The registry host a `repositoryUri` names: the published address is
/// `<registry host>/<repositoryName>`, and the login a transfer presents addresses the
/// registry rather than one repository of it.
pub(crate) fn registry_host_of(repository_uri: &str) -> &str {
    repository_uri
        .split_once('/')
        .map_or(repository_uri, |(host, _)| host)
}

/// The login the Amazon ECR User Guide documents, piped into `docker login` exactly as it
/// writes it.
fn login_command(registry: &str) -> String {
    format!(
        "aws ecr get-login-password --region $AWS_DEFAULT_REGION | docker login --username AWS \
         --password-stdin {registry}"
    )
}

/// The commands a build that SEEDS a repository runs: a Dockerfile, the login, the image and
/// the push, addressed through the repository address the build was handed.
fn seed_commands(registry: &str) -> Vec<String> {
    vec![
        "printf \"FROM scratch\\n\" > Dockerfile".to_string(),
        login_command(registry),
        format!("docker build -t $REPO_URI:{BASE_TAG} ."),
        format!("docker push $REPO_URI:{BASE_TAG}"),
    ]
}

/// The commands a build that PULLS runs: it downloads the seeded image, tags the very image
/// it delivered and pushes it back, so the tag it leaves behind says whether the pull
/// happened.
fn pull_commands(registry: &str) -> Vec<String> {
    vec![
        login_command(registry),
        format!("docker pull $REPO_URI:{BASE_TAG}"),
        format!("docker tag $REPO_URI:{BASE_TAG} $REPO_URI:{VERIFIED_TAG}"),
        format!("docker push $REPO_URI:{VERIFIED_TAG}"),
    ]
}

/// What a stage does to the policy of the repository it can deny before it builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shared {
    /// Whatever the stage before it left in force.
    Unchanged,
    /// A document denying the build's role the pull actions.
    DenyingTheRole,
    /// No document at all: the deny is taken away again.
    Nothing,
}

/// One stage of the differential: what the repository shares itself with, the build to run
/// and what it must come to rest in.
struct Stage {
    /// The case, named in every assertion.
    case: &'static str,
    /// Whether the build addresses the repository whose policy the stages change.
    on_denied_repository: bool,
    /// What the policy of THAT repository states while this stage's build runs.
    shared: Shared,
    /// Whether the build PULLS the seeded image (and pushes the very image it delivered),
    /// rather than seeding the repository.
    pull: bool,
    /// The `buildStatus` the build must come to rest in.
    status: &'static str,
    /// The tags the addressed repository holds once the build has been read.
    held: Vec<&'static str>,
}

/// RULE: a repository's own policy decides the registry calls a build makes against it — an
/// explicit `Deny` for the role the build RUNS AS withholds the pull, so the build FAILS and
/// the tag it would have delivered is absent, and once that policy is gone the identical
/// build succeeds and the tag is there. Every verdict is read off the build record a client
/// polls `BatchGetBuilds` for until the build reports itself complete.
#[tokio::test]
async fn a_repository_policy_decides_a_pull_build() {
    let router = emulator();
    let denied_repository = "first-read-denied";
    let allowed_repository = "first-read-allowed";
    let denied_uri = created_repository(&router, denied_repository).await;
    let allowed_uri = created_repository(&router, allowed_repository).await;
    let registry = registry_host_of(&denied_uri).to_string();
    assert_eq!(
        registry_host_of(&allowed_uri),
        registry,
        "both repositories belong to this account's one registry, got {allowed_uri}"
    );

    // The role the builds RUN AS: its own documents allow the whole round trip, so the only
    // document that can withhold anything below is a repository's own policy.
    let role = role_stating(
        &router,
        "codebuild-first-read-registry",
        json!([
            {"Effect": "Allow", "Action": REGISTRY_ACTIONS, "Resource": "*"},
            {"Effect": "Allow", "Action": LOG_ACTIONS, "Resource": "*"},
        ]),
    )
    .await;

    // ONE project, as a client drives this: the repository a build addresses is an
    // environment variable it is started with, and the commands it runs are the buildspec
    // override it is started with.
    let project = "first-read-registry-proj";
    codebuild(
        &router,
        "the suite's own records",
        "CreateProject",
        &project_body(
            project,
            &role,
            &buildspec(
                &seed_commands(&registry)
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<&str>>(),
            ),
            privileged_environment(),
        ),
    )
    .await;

    let deny_for_the_role = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Deny",
            "Principal": {"AWS": role.clone()},
            "Action": PULL_ACTIONS,
        }],
    })
    .to_string();

    let stages: Vec<Stage> = vec![
        Stage {
            case: "the seed of the repository whose policy denies the pull later",
            on_denied_repository: true,
            shared: Shared::Unchanged,
            pull: false,
            status: SUCCEEDED,
            held: vec![BASE_TAG],
        },
        Stage {
            case: "the seed of the repository nothing ever denies",
            on_denied_repository: false,
            shared: Shared::Unchanged,
            pull: false,
            status: SUCCEEDED,
            held: vec![BASE_TAG],
        },
        Stage {
            case: "a pull of the repository whose policy denies the build's role",
            on_denied_repository: true,
            shared: Shared::DenyingTheRole,
            pull: true,
            status: FAILED,
            held: vec![BASE_TAG],
        },
        Stage {
            case: "the same pull of the repository nothing ever denied",
            on_denied_repository: false,
            shared: Shared::Unchanged,
            pull: true,
            status: SUCCEEDED,
            held: vec![BASE_TAG, VERIFIED_TAG],
        },
        Stage {
            case: "the identical pull once the deny is gone",
            on_denied_repository: true,
            shared: Shared::Nothing,
            pull: true,
            status: SUCCEEDED,
            held: vec![BASE_TAG, VERIFIED_TAG],
        },
    ];

    for stage in &stages {
        let case = stage.case;
        let (repository, uri) = if stage.on_denied_repository {
            (denied_repository, denied_uri.as_str())
        } else {
            (allowed_repository, allowed_uri.as_str())
        };
        // The document the repository the stages change carries while this stage's build
        // runs, stored and removed through Amazon ECR's own operations.
        match stage.shared {
            Shared::Unchanged => {}
            Shared::DenyingTheRole => {
                ecr_ok(
                    &router,
                    case,
                    "SetRepositoryPolicy",
                    &json!({
                        "repositoryName": denied_repository,
                        "policyText": deny_for_the_role,
                    }),
                )
                .await;
            }
            Shared::Nothing => {
                ecr_ok(
                    &router,
                    case,
                    "DeleteRepositoryPolicy",
                    &json!({"repositoryName": denied_repository}),
                )
                .await;
            }
        }

        let mut overrides = json!({
            "environmentVariablesOverride": [
                {"name": "REPO_URI", "value": uri, "type": "PLAINTEXT"},
            ],
        });
        if stage.pull {
            let commands = pull_commands(&registry);
            let written: Vec<&str> = commands.iter().map(String::as_str).collect();
            if let Value::Object(target) = &mut overrides {
                target.insert(
                    "buildspecOverride".to_string(),
                    json!(buildspec(&written)),
                );
            }
        }
        let id = started(&router, case, project, overrides).await;

        // What a client polling this build is told once the clock owes it its outcome. The
        // read straight after the start reports a build that is still being provisioned,
        // which is the first half of this suite's rule.
        assert_in_flight(
            case,
            "the first read after the start",
            &read_once(&router, case, &id).await,
        );
        let build = read_until_complete(&router, case, &id).await;
        assert_eq!(
            build["buildStatus"],
            json!(stage.status),
            "case {case:?}: the build must come to rest {}, got {build}",
            stage.status
        );

        // WHY it came to that, for the build a document withheld the pull from: the refusal
        // the command reported, in the build's own log.
        if stage.status == FAILED {
            let group = build["logs"]["groupName"].as_str().unwrap_or_default();
            let stream = build["logs"]["streamName"].as_str().unwrap_or_default();
            let messages = delivered_messages(&router, group, stream)
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: CloudWatch Logs must hold {group}/{stream}")
                });
            let reported = messages.join("\n");
            let expected = format!(
                "is not authorized to perform: {FIRST_PULL_ACTION} on resource: {} with an \
                 explicit deny in a resource-based policy",
                repository_arn(denied_repository)
            );
            assert!(
                reported.contains(&expected),
                "case {case:?}: expected {expected:?} in the build's log, got {messages:?}"
            );
        }

        // What the REGISTRY holds is what says whether the transfer happened, read through
        // Amazon ECR's own listing rather than out of the build record.
        let held = image_tags(&router, case, repository).await;
        let mut expected: Vec<String> = stage.held.iter().map(|tag| (*tag).to_string()).collect();
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected {repository} to hold {expected:?}, got {held:?}"
        );

        // And what a client asking ABOUT the pull's own tag is told: an `imageIds` entry the
        // repository answers nothing to is refused `ImageNotFoundException`, echoing the
        // entry the request sent.
        let (status, class, message) =
            described_image(&router, repository, &json!({"imageTag": VERIFIED_TAG})).await;
        if stage.held.contains(&VERIFIED_TAG) {
            assert_eq!(
                status, 200,
                "case {case:?}: the tag the pull delivered is described, got {status} with \
                 {class:?} {message:?}"
            );
        } else {
            assert_eq!(
                (status, class.as_str()),
                (400, "ImageNotFoundException"),
                "case {case:?}: a tag no pull delivered is refused ImageNotFoundException, \
                 got {status} with {class:?} {message:?}"
            );
            let expected =
                image_not_found_message(UNSET_IDENTIFIER_MEMBER, VERIFIED_TAG, repository);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal to echo the requested entry as \
                 {expected:?}, got {message:?}"
            );
        }
    }
}
