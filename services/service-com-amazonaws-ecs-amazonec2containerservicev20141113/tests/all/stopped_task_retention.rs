// SPDX-License-Identifier: CC0-1.0

//! What this emulator does with the record of a task that has STOPPED when the task map
//! reaches the ceiling this emulator holds itself to, driven end to end over the shared wire
//! harness in [`crate::ecs_wire`].
//!
//! The rule under test:
//!
//! > `DescribeTasks` states what a stopped task IS: a record Amazon ECS reports for a while
//! > and then purges — "currently, stopped tasks appear in the returned results for at least
//! > one hour". So the records this store has to hold are the LIVE tasks plus the stopped ones
//! > it still reports, and the ceiling this emulator holds the task map to
//! > (`state::MAX_TASKS`, a bound of the emulator's own — the real service publishes none)
//! > falls on the records it no longer owes anybody: the stopped ones, oldest stop first
//! > (`state::MAX_STOPPED_TASKS`). It never falls on the work a caller asks for. A placement
//! > refused, or a service's shortfall left unplaced, because of tasks that have already
//! > stopped is work refused for a reason the real service has none of — and one service whose
//! > revision cannot stay up would otherwise wedge the whole store, because its scheduler
//! > replaces every task it loses ("if any of your tasks fail or stop, the Amazon ECS service
//! > scheduler launches another instance of your task definition to replace it") and each
//! > replacement leaves another stopped record behind.
//!
//! The rows differ along HOW a record came to be stopped — which is what the rule generalises
//! over, a stopped record being a stopped record however it got there: a task a caller stopped
//! with `StopTask`, and a task that ended the work it was placed to do on its own. Both are
//! reclaimed, in the order they stopped, while the task that is still RUNNING is kept
//! whatever the map holds.
//!
//! Nothing here reaches into the state struct: every task asserted is read back through
//! `DescribeTasks` and `RunTask`'s own answer, so a store that refused a placement, or dropped
//! a live task, cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::{
    MAX_STOPPED_TASKS, MAX_TASKS,
};

use crate::ecs_wire::{cluster_with_capacity, list, ok, poll_until, service, string};
use crate::task_lifecycle::container;

/// The cluster every task below runs in.
const CLUSTER: &str = "stoppedretention";

/// The family of the tasks that END: a container whose program runs and returns, so the task
/// it belongs to finishes the work it was placed to do and stops by itself.
const ENDING_FAMILY: &str = "retentionending";

/// That program: one command that returns successfully, which is a whole run.
const ENDING_PROGRAM: [&str; 3] = ["sh", "-c", "exit 0"];

/// The image those containers start from.
const ENDING_IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:2023";

/// The family of the task that STAYS UP: an image whose own command is a server in the
/// foreground, so the task it runs holds `RUNNING` for the whole suite.
const LIVE_FAMILY: &str = "retentionlive";

/// The image that server starts from.
const LIVE_IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// How many tasks one `RunTask` places: `RunTask$count` is "the number of instantiated tasks
/// to place ... up to 10 tasks per call".
const PER_CALL: usize = 10;

/// How many `RunTask` calls the fill makes. Their tasks, plus the batch a caller stops, carry
/// the stopped records past [`MAX_STOPPED_TASKS`] — which is what makes the reclamation
/// observable — while staying inside [`MAX_TASKS`], so nothing here is placed into a map that
/// is already full.
const FILL_CALLS: usize = (MAX_STOPPED_TASKS + MAX_STOPPED_TASKS / 2) / PER_CALL;

/// `Task$lastStatus` of a task that is up, and of one that has stopped.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// The `Failure$reason` `DescribeTasks` reports for an id this store holds no task for.
const MISSING: &str = "MISSING";

/// Register one revision of `family` whose single container starts from `image` and runs
/// `program` when the definition states one.
async fn register(
    router: &MultiServiceRouter,
    family: &str,
    image: &str,
    program: Option<&[&str]>,
    case: &str,
) {
    let mut definition = container("app", image);
    if let Some(program) = program {
        definition["command"] = json!(program);
    }
    ok(
        router,
        "RegisterTaskDefinition",
        json!({ "family": family, "containerDefinitions": [definition] }),
        case,
    )
    .await;
}

/// Place `count` tasks of `family` and answer their ARNs, asserting the placement was made:
/// the ceiling is never what refuses one, so a call that places fewer tasks than it asked for
/// is the failure this suite is about.
async fn run_tasks(
    router: &MultiServiceRouter,
    family: &str,
    count: usize,
    case: &str,
) -> Vec<String> {
    let body = ok(
        router,
        "RunTask",
        json!({ "cluster": CLUSTER, "taskDefinition": family, "count": count }),
        case,
    )
    .await;
    let placed: Vec<String> = list(&body, "tasks", case)
        .iter()
        .map(|task| string(task, "taskArn", case))
        .collect();
    assert_eq!(
        placed.len(),
        count,
        "case {case:?}: expected {count} task(s) placed, got {body}"
    );
    assert!(
        list(&body, "failures", case).is_empty(),
        "case {case:?}: expected no placement failure, got {body}"
    );
    placed
}

/// `DescribeTasks` over `arns` — at most [`PER_CALL`] times ten ids, which is the batch the
/// operation accepts.
async fn describe(router: &MultiServiceRouter, arns: &[String], case: &str) -> Value {
    ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await
}

/// The `lastStatus` `DescribeTasks` reports for `arn`, and `None` for an id the store no
/// longer holds a task for — which it reports as a `MISSING` failure.
async fn status_of(router: &MultiServiceRouter, arn: &str, case: &str) -> Option<String> {
    let body = describe(router, &[arn.to_string()], case).await;
    let reported = list(&body, "tasks", case)
        .into_iter()
        .next()
        .map(|task| string(&task, "lastStatus", case));
    if reported.is_none() {
        let failures = list(&body, "failures", case);
        let reasons: Vec<String> = failures
            .iter()
            .map(|failure| string(failure, "reason", case))
            .collect();
        assert_eq!(
            reasons,
            vec![MISSING.to_string()],
            "case {case:?}: a task this store no longer holds is reported missing, got {body}"
        );
    }
    reported
}

#[tokio::test(flavor = "current_thread")]
async fn the_task_maps_ceiling_falls_on_the_oldest_stopped_records_and_never_on_a_live_task() {
    let case = "the ceiling falls on the oldest stopped records";
    let router = service();
    cluster_with_capacity(&router, CLUSTER, case).await;
    register(
        &router,
        ENDING_FAMILY,
        ENDING_IMAGE,
        Some(&ENDING_PROGRAM),
        case,
    )
    .await;
    register(&router, LIVE_FAMILY, LIVE_IMAGE, None, case).await;

    // The task that is still wanted RUNNING throughout: its container's own command is a
    // server in the foreground, so nothing ends it.
    let live = run_tasks(&router, LIVE_FAMILY, 1, case)
        .await
        .into_iter()
        .next()
        .expect("one task was placed");

    // Row one: a batch a CALLER stops, which is the earliest stop in the store.
    let caller_stopped = run_tasks(&router, ENDING_FAMILY, PER_CALL, case).await;
    for arn in &caller_stopped {
        ok(
            &router,
            "StopTask",
            json!({ "cluster": CLUSTER, "task": arn, "reason": "making room" }),
            case,
        )
        .await;
    }

    // Row two: the tasks that end the work they were placed to do on their own. Every call is
    // asserted to have placed what it asked for, so a ceiling that refused one would fail here
    // rather than later.
    let mut ended: Vec<Vec<String>> = Vec::new();
    for _ in 0..FILL_CALLS {
        ended.push(run_tasks(&router, ENDING_FAMILY, PER_CALL, case).await);
    }
    let held = caller_stopped.len() + ended.len() * PER_CALL + 1;
    assert!(
        held <= MAX_TASKS,
        "case {case:?}: this suite places {held} tasks, which must fit inside the {MAX_TASKS} \
         the store holds"
    );
    assert!(
        held > MAX_STOPPED_TASKS,
        "case {case:?}: this suite places {held} tasks, which must carry the stopped records \
         past the {MAX_STOPPED_TASKS} the store keeps"
    );

    // Both rows are reclaimed once the stopped records pass what the store keeps, oldest stop
    // first: the batch the caller stopped went first, so it is the first to go.
    let oldest = caller_stopped.first().cloned().expect("a stopped batch");
    poll_until(
        case,
        "the oldest stopped record to be reclaimed",
        || async {
            json!({ "lastStatus": status_of(&router, &oldest, case).await })
        },
        |reported| reported["lastStatus"].is_null(),
    )
    .await;
    for arn in &caller_stopped {
        assert!(
            status_of(&router, arn, case).await.is_none(),
            "case {case:?}: expected the whole of the oldest stopped batch to be reclaimed, \
             {arn} is still reported"
        );
    }

    // The stops the store still REPORTS are the most recent ones: the last batch placed is the
    // last to stop, so it is kept.
    let newest = ended.last().cloned().expect("a filled batch");
    for arn in &newest {
        let reported = status_of(&router, arn, case).await;
        assert!(
            reported.is_some(),
            "case {case:?}: expected the most recent stops to still be reported, {arn} is not"
        );
    }
    let newest_statuses = poll_until(
        case,
        "the most recent batch to report the stop it reached",
        || async {
            json!({ "tasks": list(&describe(&router, &newest, case).await, "tasks", case) })
        },
        |reported| {
            let tasks = list(reported, "tasks", case);
            tasks.len() == PER_CALL
                && tasks
                    .iter()
                    .all(|task| string(task, "lastStatus", case) == STOPPED)
        },
    )
    .await;
    assert_eq!(
        list(&newest_statuses, "tasks", case).len(),
        PER_CALL,
        "case {case:?}: expected every task of the most recent batch back, got \
         {newest_statuses}"
    );

    // The LIVE task is kept whatever the map holds: what a caller asked to run is not this
    // emulator's to drop.
    assert_eq!(
        status_of(&router, &live, case).await.as_deref(),
        Some(RUNNING),
        "case {case:?}: expected the task that is still wanted running to be kept and running"
    );

    // And the store still PLACES: the ceiling fell on records nobody is owed, so the work a
    // caller asks for afterwards is served.
    let after = run_tasks(&router, ENDING_FAMILY, PER_CALL, case).await;
    let placed = describe(&router, &after, case).await;
    assert_eq!(
        list(&placed, "tasks", case).len(),
        PER_CALL,
        "case {case:?}: expected the tasks placed after the reclamation to be held, got \
         {placed}"
    );
}
