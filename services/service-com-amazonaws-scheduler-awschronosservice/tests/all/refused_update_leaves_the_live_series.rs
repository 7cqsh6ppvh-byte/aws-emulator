// SPDX-License-Identifier: CC0-1.0

//! What a REFUSED `UpdateSchedule` leaves a schedule that is already delivering: end to
//! end over the wire through the real `MultiServiceRouter`, with Amazon SQS and IAM
//! mounted beside EventBridge Scheduler on ONE engine — so each row is judged where a
//! client observes it, in what the service reports for the schedule and in what its
//! target is handed at the occurrences that follow.
//!
//! RULE: EventBridge Scheduler resolves the execution role a write states on EVERY
//! mutating call that states one, BEFORE the schedule is written, so a write naming a role
//! it cannot assume is refused with 400 `ValidationException`
//! (`smithy_query(query="operation", operation="UpdateSchedule")`) carrying the fixed
//! sentence [`EXECUTION_ROLE_REFUSAL`] and nothing of the schedule changes: a client's
//! next read reports the configuration the last ACCEPTED write left, and every occurrence
//! after the refusal is dispatched from that same configuration — the role it names and
//! the `Input` it hands over. An accepted write is what moves the schedule, so the
//! schedule can still be re-pointed at a role the scheduler may assume.
//!
//! The rows span the class rather than one recorded case: they differ along WHY the role
//! the update states cannot be assumed — this account holds no such role, holds none under
//! the path the ARN names, the role is another account's, and the role exists here but
//! trusts another service. Which roles those are is the one enumeration this crate keeps
//! (`tests/all/execution_role_on_update.rs`), where the refusal of an update against a
//! schedule that is NOT delivering, and the create's half of the same rule, are asserted.
//!
//! Every wait here looks again until the condition it waits on holds, on a generous
//! deadline; nothing is asserted about elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::EXECUTION_ROLE_REFUSAL;
use smithy_server_runtime::MultiServiceRouter;

// The role classes a write cannot be served for, built in IAM where the class needs a
// role to exist (`tests/all/execution_role_on_update.rs`).
use crate::execution_role_on_update::{role_of, Role};
// The emulator, the queue setup, the execution-role builder and the queue readers this
// crate's invocation suites share (`tests/all/schedule_invocation.rs`).
use crate::schedule_invocation::{
    at_expression_body, bodies, drain, emulator, given_execution_role_for, given_queue,
    schedule_read, scheduler, seconds_from_now, POLL_INTERVAL,
};
use crate::wire_harness::{error_code, error_message};

/// The group a schedule lands in when the write names none.
const DEFAULT_GROUP: &str = "default";

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="UpdateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The series a delivering schedule is created with: the shortest cadence a `rate(...)`
/// expression states, whose first occurrence is the instant the series opens at — the
/// write that armed it — so a row sees the schedule delivering without waiting a period
/// for it.
const EVERY_MINUTE: &str = "rate(1 minute)";

/// How far ahead the one-occurrence rows state their occurrence: long enough that the
/// handful of in-process calls before it — the create, the update and the read — are done
/// with, and the occurrence therefore falls AFTER the refusal.
const OCCURRENCE_IN: u64 = 10;

/// The `Input` the schedule is CREATED with, and the one every occurrence after a refused
/// update must still carry.
const INPUT_BEFORE: &str = r#"{"marker":"the role the last accepted write left"}"#;

/// The `Input` the refused update states, which no occurrence may ever carry — and which
/// an ACCEPTED update's occurrences do.
const INPUT_AFTER: &str = r#"{"marker":"the role the refused update stated"}"#;

/// The `Description` the schedule is created with, and one of the members a full-replace
/// update would have replaced.
const DESCRIPTION_BEFORE: &str = "the description the create left";

/// The `Description` the refused update states. See [`DESCRIPTION_BEFORE`].
const DESCRIPTION_AFTER: &str = "the description the refused update stated";

/// The two values `ScheduleState` admits
/// (`smithy_query(query="shape", shape="com.amazonaws.scheduler#ScheduleState")`), one of
/// which a refused update would have moved the schedule onto.
const ENABLED_STATE: &str = "ENABLED";
/// See [`ENABLED_STATE`].
const DISABLED_STATE: &str = "DISABLED";

/// How long a row waits for a delivery it expects: generous rather than tight, because a
/// host running every suite at once is slow at everything.
const PATIENCE: Duration = Duration::from_secs(90);

/// One row: the class of role the update states, and why no write may be served for it.
struct Row {
    case: &'static str,
    role: Role,
}

const ROWS: &[Row] = &[
    Row {
        case: "a role this account does not hold",
        role: Role::Absent,
    },
    Row {
        case: "a role under a path this account holds nothing under",
        role: Role::AbsentUnderAPath,
    },
    Row {
        case: "another account's role",
        role: Role::OtherAccount,
    },
    Row {
        case: "a role of this account that trusts another service",
        role: Role::TrustsAnotherService,
    },
];

/// Every row: a schedule that is DELIVERING when the update arrives is left exactly as it
/// was — the refusal is the modelled one, the read reports the whole configuration the
/// create left, the payload the refused update stated reaches the target never — and an
/// update stating a role the scheduler may assume still moves the schedule, which is what
/// makes the refusal a refusal and not a stopped clock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_update_leaves_a_delivering_schedule_exactly_as_it_was() {
    let emulator = emulator();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (url, queue_arn) = given_queue(&emulator, case, &format!("live-target-{index}")).await;
        let original = given_execution_role_for(
            &emulator,
            case,
            &format!("live-role-{index}"),
            &[&queue_arn],
        )
        .await;

        let name = format!("live-{index}");
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(definition(
                EVERY_MINUTE,
                &queue_arn,
                &original,
                INPUT_BEFORE,
                DESCRIPTION_BEFORE,
                ENABLED_STATE,
            )),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );
        // The schedule IS delivering before the update arrives, so what the rows below
        // assert is what a refusal leaves a WORKING configuration on.
        awaited_delivery(&emulator, case, &url, INPUT_BEFORE).await;
        drain(&emulator, &url).await;

        let stated = role_of(&emulator, case, row.role, index, &queue_arn).await;
        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(definition(
                EVERY_MINUTE,
                &queue_arn,
                &stated,
                INPUT_AFTER,
                DESCRIPTION_AFTER,
                DISABLED_STATE,
            )),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal for {stated:?}, got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            EXECUTION_ROLE_REFUSAL,
            "case {case:?}: expected the execution-role sentence, got {answered}"
        );

        // Nothing of the schedule moved: a full-replace update that is refused replaces
        // none of the members it stated.
        let (status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        assert_eq!(
            (
                read["Target"]["RoleArn"].as_str(),
                read["Target"]["Input"].as_str(),
                read["Description"].as_str(),
                read["State"].as_str(),
            ),
            (
                Some(original.as_str()),
                Some(INPUT_BEFORE),
                Some(DESCRIPTION_BEFORE),
                Some(ENABLED_STATE),
            ),
            "case {case:?}: expected the configuration the create left, got {read}"
        );
        // And the payload the refused update stated was handed to nothing: the dispatch
        // follows the stored definition, which never carried it.
        let held = bodies(&emulator, &url).await;
        assert!(
            !held.iter().any(|body| body == INPUT_AFTER),
            "case {case:?}: expected no delivery of the refused update's payload, got {held:?}"
        );

        // An ACCEPTED update does move the schedule, so the refusal above is the role's
        // and not a write path that had stopped working.
        let live = given_execution_role_for(
            &emulator,
            case,
            &format!("repointed-role-{index}"),
            &[&queue_arn],
        )
        .await;
        let (status, applied) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(definition(
                EVERY_MINUTE,
                &queue_arn,
                &live,
                INPUT_AFTER,
                DESCRIPTION_AFTER,
                ENABLED_STATE,
            )),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the re-pointing update to be served, got {status} {applied}"
        );
        awaited_delivery(&emulator, case, &url, INPUT_AFTER).await;
    }
}

/// Every row: the occurrence that falls AFTER a refused update is dispatched from the
/// configuration the last accepted write left — invoked as the role that write named, and
/// handing over the `Input` it named — so a refused update costs the schedule not one
/// delivery.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_occurrence_after_a_refused_update_carries_the_definition_the_create_left() {
    let emulator = emulator();
    // Every row is written first and read afterwards, so the one occurrence each row
    // states falls once all the writes are done rather than once that row is.
    let mut pending = Vec::new();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (url, queue_arn) =
            given_queue(&emulator, case, &format!("occurrence-target-{index}")).await;
        let original = given_execution_role_for(
            &emulator,
            case,
            &format!("occurrence-role-{index}"),
            &[&queue_arn],
        )
        .await;
        // The one occurrence this row states, named once and stated by both of its
        // writes: the update is a full replacement, so it carries the same expression.
        let occurrence = format!(
            "at({})",
            at_expression_body(seconds_from_now(OCCURRENCE_IN))
        );

        let name = format!("occurrence-{index}");
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(definition(
                &occurrence,
                &queue_arn,
                &original,
                INPUT_BEFORE,
                DESCRIPTION_BEFORE,
                ENABLED_STATE,
            )),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );

        let stated = role_of(&emulator, case, row.role, index, &queue_arn).await;
        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(definition(
                &occurrence,
                &queue_arn,
                &stated,
                INPUT_AFTER,
                DESCRIPTION_AFTER,
                ENABLED_STATE,
            )),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal for {stated:?}, got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            EXECUTION_ROLE_REFUSAL,
            "case {case:?}: expected the execution-role sentence, got {answered}"
        );
        pending.push((case, url));
    }

    for (case, url) in pending {
        // The occurrence is performed with the role and the payload the create left on the
        // schedule, which is what a client that retried the update would have kept.
        awaited_delivery(&emulator, case, &url, INPUT_BEFORE).await;
        let held = bodies(&emulator, &url).await;
        assert!(
            !held.iter().any(|body| body == INPUT_AFTER),
            "case {case:?}: expected no delivery of the refused update's payload, got {held:?}"
        );
    }
}

/// A whole `CreateSchedule`/`UpdateSchedule` body: both carry the same members, which is
/// what makes an update a statement of the schedule's whole configuration — and what makes
/// a refused one observable in every member it stated.
fn definition(
    expression: &str,
    target_arn: &str,
    role_arn: &str,
    input: &str,
    description: &str,
    state: &str,
) -> Value {
    json!({
        "ScheduleExpression": expression,
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": state,
        "Description": description,
        "Target": { "Arn": target_arn, "RoleArn": role_arn, "Input": input },
    })
}

/// Look again until the queue at `url` holds `body`, or fail naming what it holds instead.
async fn awaited_delivery(router: &MultiServiceRouter, case: &str, url: &str, body: &str) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let held = bodies(router, url).await;
        if held.iter().any(|held| held == body) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected a delivery of {body:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
