// SPDX-License-Identifier: CC0-1.0

//! What becomes of a build's run when the call that admitted it goes away.
//!
//! RULE under test: a build that has been admitted RUNS, on the clock, independently of the
//! request that happened to read it. A reporting operation materialises the transitions the
//! clock owes, and it claims a due build's run before performing it so that two calls arriving
//! together run one build once — but the run belongs to the build, not to that call: a caller
//! that stops waiting for its answer (an abandoned or timed-out HTTP request, whose future
//! this service then stops driving) does not take the run with it. The build still reaches a
//! terminal `buildStatus`, that status is whatever its OWN commands came to, the effects those
//! commands have on the services they reach still happen, and they happen ONCE — one build has
//! one run, so no number of abandoned calls can start a second run of it or leave it holding a
//! claim nobody is honouring.
//!
//! Why a client cares: a caller that stops waiting for one answer is ordinary client
//! behaviour, and it is invisible to the next caller. A build that such a call could wedge
//! would report `IN_PROGRESS` for ever however often a client polls it, so a client could
//! never tell "the build is still running" from "this build will never finish", and every
//! observable that follows a terminal build — the image its commands pushed, its log, the
//! status a pipeline gates on — would be unreachable.
//!
//! The suite drives this through the operations a client drives, on the four services that
//! own what a container build touches: IAM holds the role the build RUNS AS, Amazon ECR holds
//! the registry its commands push to, CloudWatch Logs holds its output and CodeBuild runs the
//! build. Two facts about each row cannot be read through an operation, because every
//! operation that reports a build is one that would ITSELF perform the run — that the clock
//! owed the run when the call went away, and that the build then ended with NO call driving it
//! — so those two are read off the store the handlers themselves write; everything a client
//! would see goes through the operations, and what the registry holds comes from Amazon ECR's
//! own listing.
//!
//! The suite is named for the other half of the same rule, the one the guard a run holds its
//! claim in states: a run that is LOST — a task that dies without recording what it answered —
//! leaves the transition the clock owes that build owed exactly as it was before the claim, so
//! the next pass over the queue owes it again rather than the build holding a claim nobody is
//! honouring.
//!
//! The rows differ along what the rule generalises over: which reporting operation was
//! abandoned, how many calls in a row went away, and what the build's own commands come to.
//!
//! The rows differ along what the rule generalises over: which reporting operation was
//! abandoned, how many calls in a row went away, and what the build's own commands come to.

use std::future::Future as _;
use std::sync::Arc;
use std::task::{Context, Waker};
use std::time::Duration;

use engine::ServiceState;
use serde_json::{json, Value};
use service_com_amazonaws_codebuild_codebuild_20161006::state::{now_millis, service_state};
use service_com_amazonaws_codebuild_codebuild_20161006::ComAmazonawsCodebuildCodebuild20161006State as CodeBuildState;
use smithy_server_runtime::MultiServiceRouter;

use super::build_log_delivery::{
    buildspec, codebuild, json_call, project_body, role_stating, CODEBUILD_TARGET, LOG_ACTIONS,
};
use super::build_outcome_at_the_first_read::{created_repository, registry_host_of};
use super::ecr_repository_policy_authorizes_a_build::{
    emulator_on, image_tags, privileged_environment,
};
use super::project_build_lifecycle::{
    read_until_complete, COMPLETED_PHASE, LOOK_AGAIN_AFTER, SETTLE_DEADLINE,
};

/// The `StatusType` values a build below comes to rest in
/// (`smithy_query(query="shape",shape="StatusType")`: SUCCEEDED, FAILED, FAULT, TIMED_OUT,
/// IN_PROGRESS, STOPPED).
const SUCCEEDED: &str = "SUCCEEDED";

/// See [`SUCCEEDED`].
const FAILED: &str = "FAILED";

/// The actions the Amazon ECR User Guide lists for pushing an image to a repository, beside
/// the registry-wide login the push presents.
const PUSH_ACTIONS: [&str; 6] = [
    "ecr:GetAuthorizationToken",
    "ecr:BatchCheckLayerAvailability",
    "ecr:InitiateLayerUpload",
    "ecr:UploadLayerPart",
    "ecr:CompleteLayerUpload",
    "ecr:PutImage",
];

/// The repository every build below pushes to, so what the registry holds says which builds
/// really ran their commands.
const REPOSITORY: &str = "abandoned-run-images";

/// How long this suite looks for a condition it waits on. Generous on purpose: every wait ends
/// on the CONDITION, and the deadline is only there so a condition that never holds fails the
/// test instead of hanging it.
const CONDITION_DEADLINE: Duration = SETTLE_DEADLINE;

/// Whether the clock owes `id`'s run NOW.
///
/// Read off the store rather than through a reporting operation: every operation that reports
/// a build is one that would itself perform the run this suite's rows take away from their
/// caller, so asking one would settle the very build the row is about.
fn run_is_due(state: &ServiceState<CodeBuildState>, id: &str) -> bool {
    state
        .lock()
        .builds
        .get(id)
        .is_some_and(|stored| now_millis() >= stored.settle_due_millis)
}

/// Whether the store holds an ENDED build for `id` — what a run that has been performed and
/// recorded leaves, and what no call of this suite's is driving.
fn has_ended(state: &ServiceState<CodeBuildState>, id: &str) -> bool {
    state
        .lock()
        .builds
        .get(id)
        .is_some_and(|stored| stored.build.build_complete)
}

/// Whether some call holds the claim on `id`'s run right now.
fn run_is_claimed(state: &ServiceState<CodeBuildState>, id: &str) -> bool {
    state
        .lock()
        .builds
        .get(id)
        .is_some_and(|stored| stored.run_claimed)
}

/// Drive one call as far as it gets before it first has to WAIT, and then DROP it.
///
/// That is the position this service is in when the caller stops waiting for an answer: the
/// request is no longer served, so nothing drives its future again. The call is polled exactly
/// once, with a waker nothing wakes, so where it is abandoned is the same every run and never
/// depends on how fast the host is.
///
/// The assertion is what keeps the rows that use this from going vacuous: the call really did
/// get as far as claiming `id`'s run before it had to wait, which is the position the rule is
/// about and which would stop holding if the first point the handler waits at ever moved ahead
/// of the claim.
async fn abandoned(
    router: &MultiServiceRouter,
    state: &ServiceState<CodeBuildState>,
    case: &str,
    id: &str,
    operation: &str,
    body: &Value,
) {
    let mut call = Box::pin(json_call(
        router,
        "codebuild",
        CODEBUILD_TARGET,
        operation,
        body,
    ));
    let _ = call.as_mut().poll(&mut Context::from_waker(Waker::noop()));
    assert!(
        run_is_claimed(state, id),
        "case {case:?}: the {operation} call must hold the claim on the build {id}'s run by \
         the time it first has to wait"
    );
    drop(call);
}

/// One row: which call went away, how many times over, what the build's commands are and what
/// the build must come to rest in.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The reporting operation that went away.
    operation: &'static str,
    /// The body that call carried — `None` for a read of the row's own build, whose request is
    /// only known once the build has been started.
    body: Option<Value>,
    /// How many calls in a row went away before anything read the build to the end.
    abandoned: usize,
    /// A command the build runs AFTER its push, which is what decides the outcome the build
    /// comes to rest in — `None` for a build whose commands all succeed.
    failing_command: Option<&'static str>,
    /// The `buildStatus` the build must come to rest in.
    status: &'static str,
}

/// RULE: a build whose admitting call went away still runs — the run is the build's and not
/// the request's, so the build ends with nothing driving it, comes to rest in what its own
/// commands came to, and leaves in the registry what they pushed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_build_whose_call_goes_away_still_runs_and_ends() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(Arc::clone(&engine));
    let state = service_state(&*engine).expect("the engine holds this service's store");
    let uri = created_repository(&router, REPOSITORY).await;
    let registry = registry_host_of(&uri).to_string();

    // The role the builds RUN AS: its own documents allow the whole push and the delivery of
    // the build's output, so nothing below is decided by a permission.
    let role = role_stating(
        &router,
        "codebuild-abandoned-run",
        json!([
            {"Effect": "Allow", "Action": PUSH_ACTIONS, "Resource": "*"},
            {"Effect": "Allow", "Action": LOG_ACTIONS, "Resource": "*"},
        ]),
    )
    .await;

    let rows: Vec<Row> = vec![
        Row {
            case: "a read of the build that went away once",
            operation: "BatchGetBuilds",
            body: None,
            abandoned: 1,
            failing_command: None,
            status: SUCCEEDED,
        },
        Row {
            case: "a read of the build that went away twice over",
            operation: "BatchGetBuilds",
            body: None,
            abandoned: 2,
            failing_command: None,
            status: SUCCEEDED,
        },
        Row {
            case: "another reporting operation that went away",
            operation: "ListBuildBatches",
            body: Some(json!({})),
            abandoned: 1,
            failing_command: None,
            status: SUCCEEDED,
        },
        Row {
            case: "a build whose own commands fail after the push",
            operation: "BatchGetBuilds",
            body: None,
            abandoned: 1,
            failing_command: Some("cat /no/such/file"),
            status: FAILED,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let tag = format!("ran-{index}");
        let project = format!("abandoned-run-proj-{index}");
        // The commands AWS documents for pushing an image from a build, with the login piped
        // into `docker login --password-stdin` as the Amazon ECR User Guide writes it.
        let mut commands = vec![
            "printf \"FROM scratch\\n\" > Dockerfile".to_string(),
            format!(
                "aws ecr get-login-password --region $AWS_DEFAULT_REGION | docker login \
                 --username AWS --password-stdin {registry}"
            ),
            format!("docker build -t {uri}:{tag} ."),
            format!("docker push {uri}:{tag}"),
        ];
        commands.extend(row.failing_command.map(str::to_string));
        let written: Vec<&str> = commands.iter().map(String::as_str).collect();
        codebuild(
            &router,
            case,
            "CreateProject",
            &project_body(
                &project,
                &role,
                &buildspec(&written),
                privileged_environment(),
            ),
        )
        .await;

        let started = codebuild(
            &router,
            case,
            "StartBuild",
            &json!({"projectName": project}),
        )
        .await;
        let id = started["build"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the start must report a build id"))
            .to_string();
        let body = row
            .body
            .clone()
            .unwrap_or_else(|| json!({"ids": [id.clone()]}));

        // The row's own precondition: the clock OWES this build its run, so the call that
        // goes away next is one that claims it. Looked for in the store, because asking an
        // operation would be asking it to perform the run.
        let deadline = tokio::time::Instant::now() + CONDITION_DEADLINE;
        while !run_is_due(&state, &id) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "case {case:?}: the clock must come to owe the build {id} its run"
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }

        // The calls that go away, each leaving the run it claimed with the task performing it.
        for _ in 0..row.abandoned {
            abandoned(&router, &state, case, &id, row.operation, &body).await;
        }

        // THE RULE: the run is the build's and not the request's, so the build reaches its
        // outcome with NO call driving it — looked for in the store, because asking an
        // operation would be asking it to perform the run itself.
        let deadline = tokio::time::Instant::now() + CONDITION_DEADLINE;
        while !has_ended(&state, &id) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "case {case:?}: the build {id} must reach its outcome with no call driving it"
            );
            tokio::time::sleep(LOOK_AGAIN_AFTER).await;
        }

        // And what a client is then told: the build came to rest in what its own commands came
        // to rather than reporting itself in flight.
        let settled = read_until_complete(&router, &id).await;
        assert_eq!(
            (
                settled["buildStatus"].as_str(),
                settled["currentPhase"].as_str(),
                settled["buildComplete"].as_bool(),
            ),
            (Some(row.status), Some(COMPLETED_PHASE), Some(true)),
            "case {case:?}: expected the build to come to rest {} at {COMPLETED_PHASE}, got \
             {settled}",
            row.status
        );

        // And the commands of that run really RAN, read through Amazon ECR's own listing
        // rather than out of the build record: the push they made is in the registry.
        let held = image_tags(&router, case, REPOSITORY).await;
        assert!(
            held.contains(&tag),
            "case {case:?}: expected {REPOSITORY} to hold {tag:?}, got {held:?}"
        );

        // The record then stands: a build that reached its outcome reports the same record on
        // every later read, so no later call runs it a second time behind the client's back.
        let reread = read_until_complete(&router, &id).await;
        assert_eq!(
            reread, settled,
            "case {case:?}: a build that reached its outcome must report the same record on \
             every later read, got {reread}"
        );
    }
}
