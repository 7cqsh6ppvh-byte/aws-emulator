// SPDX-License-Identifier: CC0-1.0

//! WHICH role an `UpdateSchedule` resolves: end to end over the wire through the real
//! `MultiServiceRouter`, with Amazon SQS and IAM mounted beside EventBridge Scheduler on
//! ONE engine, so the role is resolved against the very records `CreateRole`, `DeleteRole`
//! and `UpdateAssumeRolePolicy` wrote.
//!
//! RULE: EventBridge Scheduler resolves a target's execution role on the write that HANDS
//! it over — a create, or an update stating a `Target.RoleArn` differing from the one the
//! schedule already carries — so only such a write is refused with 400
//! `ValidationException` (`smithy_query(query="operation", operation="UpdateSchedule")`)
//! and the fixed sentence [`EXECUTION_ROLE_REFUSAL`] when the role cannot be assumed; an
//! update re-stating the role the schedule already carries hands over no new role, so it
//! is not resolved and is served whatever has become of that role. Whether a role a
//! schedule already carries can still be assumed is reported where it is used, at each
//! occurrence.
//!
//! The rows span the class rather than one recorded case: they differ along what has
//! become of the role the schedule CARRIES by the time the update arrives (still live,
//! deleted from IAM, or still held but no longer trusting the scheduler) and along what
//! the update's own `Target.RoleArn` states (the stored value byte for byte, a role this
//! account does not hold, a role that trusts another service, a role the scheduler may
//! assume). Which roles those are is the enumeration this crate already keeps
//! (`tests/all/execution_role_on_update.rs`), where the refusal of an update that MOVES a
//! schedule onto a role it cannot assume, and the create's half of the same rule, are
//! asserted in full.
//!
//! Nothing here waits for an occurrence: every schedule states one occurrence an hour
//! ahead, so what is asserted is the WRITE and the read that follows it.

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::{
    EXECUTION_ROLE_REFUSAL, SCHEDULER_SERVICE_PRINCIPAL,
};
use smithy_server_runtime::MultiServiceRouter;

// The role classes a write can state, and the removal of a schedule's own role, from the
// enumeration this crate keeps (`tests/all/execution_role_on_update.rs`).
use crate::execution_role_on_update::{given_deleted_role, role_of, Role};
use crate::schedule_invocation::{
    at_expression_body, emulator, given_execution_role_for, given_queue, iam, schedule_read,
    scheduler, seconds_from_now,
};
use crate::wire_harness::{error_code, error_message};

/// The group a schedule lands in when the write names none.
const DEFAULT_GROUP: &str = "default";

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="UpdateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// A service principal that is NOT the scheduler's, for the roles and the trust documents
/// the scheduler must not be able to assume.
const OTHER_PRINCIPAL: &str = "events.amazonaws.com";

/// The `Description` every row's schedule is CREATED with, and the one a served update has
/// to replace.
const ORIGINAL_DESCRIPTION: &str = "original-desc";

/// The `State` every row's schedule is created with: the other of the two `ScheduleState`
/// values from the one a served update moves it onto, so the move is observable.
const CREATED_STATE: &str = "DISABLED";

/// The `State` every row's update states. See [`CREATED_STATE`].
const UPDATED_STATE: &str = "ENABLED";

/// How far ahead the schedules below state their one occurrence: far enough that no
/// occurrence falls due while the suite is writing and reading them, because what is
/// asserted here is the WRITE and not a delivery.
const OCCURRENCE_IN: u64 = 3_600;

/// What has become of the execution role the schedule was CREATED with by the time the
/// update arrives.
#[derive(Debug, Clone, Copy)]
enum Stored {
    /// Still held by IAM, still trusting the scheduler.
    Live,
    /// Deleted from IAM after the create — the dangling reference a client has to be able
    /// to update its way off.
    Deleted,
    /// Still held by IAM, but its trust policy now names another service, so the
    /// scheduler can no longer assume it either.
    TrustRetargeted,
}

/// What the update's own `Target.RoleArn` states.
#[derive(Debug, Clone, Copy)]
enum Stated {
    /// The role the schedule already carries, byte for byte — which a full-replace update
    /// must re-send in order to state anything else at all.
    TheStoredRole,
    /// A role this account does not hold.
    AnAbsentRole,
    /// A role this account holds whose trust policy names another service.
    ARoleTrustingAnotherService,
    /// A role this account holds that trusts the scheduler.
    AnAssumableRole,
}

/// One row: what the schedule's own role has become, what the update states, and whether
/// the update is served — which is decided by whether the update HANDS OVER a role, not by
/// whether the role the schedule carries could still be assumed.
struct Row {
    case: &'static str,
    stored: Stored,
    stated: Stated,
    served: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the stored role, deleted after the create, re-stated unchanged",
        stored: Stored::Deleted,
        stated: Stated::TheStoredRole,
        served: true,
    },
    Row {
        case: "the stored role, still live, re-stated unchanged",
        stored: Stored::Live,
        stated: Stated::TheStoredRole,
        served: true,
    },
    Row {
        case: "the stored role, no longer trusting the scheduler, re-stated unchanged",
        stored: Stored::TrustRetargeted,
        stated: Stated::TheStoredRole,
        served: true,
    },
    Row {
        case: "a role this account does not hold, over a deleted stored role",
        stored: Stored::Deleted,
        stated: Stated::AnAbsentRole,
        served: false,
    },
    Row {
        case: "a role that trusts another service, over a live stored role",
        stored: Stored::Live,
        stated: Stated::ARoleTrustingAnotherService,
        served: false,
    },
    Row {
        case: "a role this account does not hold, over a retargeted stored role",
        stored: Stored::TrustRetargeted,
        stated: Stated::AnAbsentRole,
        served: false,
    },
    Row {
        case: "an assumable role, over a deleted stored role",
        stored: Stored::Deleted,
        stated: Stated::AnAssumableRole,
        served: true,
    },
];

/// Every row: the update is served exactly where it hands this service no role the
/// schedule did not already carry, or hands over one the scheduler may assume — and a
/// served update applies every member it states, while a refused one applies none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_resolves_only_a_role_the_schedule_does_not_already_carry() {
    let emulator = emulator();
    let (_, target_arn) = given_queue(&emulator, "the suite", "unchanged-role-target").await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let role_name = format!("stored-role-{index}");
        let carried =
            given_execution_role_for(&emulator, case, &role_name, &[&target_arn]).await;

        let name = format!("unchanged-role-{index}");
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(
                &target_arn,
                &carried,
                ORIGINAL_DESCRIPTION,
                CREATED_STATE,
            )),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );

        // What has become of the role the schedule carries, done the way a client does it.
        match row.stored {
            Stored::Live => {}
            Stored::Deleted => given_deleted_role(&emulator, case, &role_name).await,
            Stored::TrustRetargeted => {
                given_retargeted_trust(&emulator, case, &role_name).await;
            }
        }

        let stated = match row.stated {
            Stated::TheStoredRole => carried.clone(),
            Stated::AnAbsentRole => role_of(&emulator, case, Role::Absent, index, &target_arn).await,
            Stated::ARoleTrustingAnotherService => {
                role_of(&emulator, case, Role::TrustsAnotherService, index, &target_arn).await
            }
            Stated::AnAssumableRole => {
                role_of(&emulator, case, Role::Assumable, index, &target_arn).await
            }
        };
        let description = format!("updated-desc-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(schedule_body(
                &target_arn,
                &stated,
                &description,
                UPDATED_STATE,
            )),
        )
        .await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to be served, got {status} {answered}"
            );
            // A served update applied every member it stated, which is what a read reports.
            let (status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetSchedule answered {status} {read}"
            );
            assert_eq!(
                (
                    read["Target"]["RoleArn"].as_str(),
                    read["Description"].as_str(),
                    read["State"].as_str(),
                ),
                (
                    Some(stated.as_str()),
                    Some(description.as_str()),
                    Some(UPDATED_STATE),
                ),
                "case {case:?}: expected the update's own configuration, got {read}"
            );
            continue;
        }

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
        // A refused update applied none of the members it stated.
        let (status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        assert_eq!(
            (
                read["Target"]["RoleArn"].as_str(),
                read["Description"].as_str(),
                read["State"].as_str(),
            ),
            (
                Some(carried.as_str()),
                Some(ORIGINAL_DESCRIPTION),
                Some(CREATED_STATE),
            ),
            "case {case:?}: expected the configuration the create left, got {read}"
        );
    }
}

/// ONE dangling role ARN, two verdicts, because the two calls hand over different things:
/// a `CreateSchedule` stating it is handing this service a role it cannot assume and is
/// refused, while an `UpdateSchedule` of the schedule that ALREADY carries it hands over
/// nothing new and is served — and the schedule is left fully ordinary, so a further
/// update re-points it at a live role.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dangling_role_refuses_a_create_and_still_serves_the_update_that_re_states_it() {
    let case = "a dangling role on two write paths";
    let emulator = emulator();
    let (_, target_arn) = given_queue(&emulator, case, "two-verdicts-target").await;
    let role_name = "two-verdicts-role";
    let dangling = given_execution_role_for(&emulator, case, role_name, &[&target_arn]).await;

    let name = "two-verdicts";
    let (status, created) = scheduler(
        &emulator,
        "POST",
        &format!("/schedules/{name}"),
        Some(schedule_body(
            &target_arn,
            &dangling,
            ORIGINAL_DESCRIPTION,
            CREATED_STATE,
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
    given_deleted_role(&emulator, case, role_name).await;

    // The create path: the role is new to the schedule it would mint, so it is resolved,
    // and the write is refused.
    let (status, refused) = scheduler(
        &emulator,
        "POST",
        &format!("/schedules/{name}-second"),
        Some(schedule_body(
            &target_arn,
            &dangling,
            ORIGINAL_DESCRIPTION,
            CREATED_STATE,
        )),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, VALIDATION_EXCEPTION),
        "case {case:?}: expected the create of {dangling:?} to be refused, got {status} {refused}"
    );
    assert_eq!(
        error_message(&refused),
        EXECUTION_ROLE_REFUSAL,
        "case {case:?}: expected the execution-role sentence, got {refused}"
    );

    // The update path, on the schedule that already carries that very ARN: served, and
    // every member it states applies.
    let dangling_description = "updated-desc-with-dangling-role";
    let (status, applied) = scheduler(
        &emulator,
        "PUT",
        &format!("/schedules/{name}"),
        Some(schedule_body(
            &target_arn,
            &dangling,
            dangling_description,
            UPDATED_STATE,
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the re-stating update to be served, got {status} {applied}"
    );
    let (status, read) = schedule_read(&emulator, DEFAULT_GROUP, name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSchedule answered {status} {read}"
    );
    assert_eq!(
        (
            read["Target"]["RoleArn"].as_str(),
            read["Description"].as_str(),
            read["State"].as_str(),
        ),
        (
            Some(dangling.as_str()),
            Some(dangling_description),
            Some(UPDATED_STATE),
        ),
        "case {case:?}: expected the re-stating update's configuration, got {read}"
    );

    // And the schedule is not wedged: it is re-pointed at a role the scheduler may assume
    // by the same call.
    let live = given_execution_role_for(&emulator, case, "two-verdicts-live", &[&target_arn]).await;
    let repointed_description = "updated-desc-2";
    let (status, repointed) = scheduler(
        &emulator,
        "PUT",
        &format!("/schedules/{name}"),
        Some(schedule_body(
            &target_arn,
            &live,
            repointed_description,
            UPDATED_STATE,
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the re-pointing update to be served, got {status} {repointed}"
    );
    let (status, read) = schedule_read(&emulator, DEFAULT_GROUP, name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSchedule answered {status} {read}"
    );
    assert_eq!(
        (
            read["Target"]["RoleArn"].as_str(),
            read["Description"].as_str(),
        ),
        (Some(live.as_str()), Some(repointed_description)),
        "case {case:?}: expected the schedule to be re-pointed at {live:?}, got {read}"
    );
}

/// Point the trust policy of the role called `name` at another service, so the scheduler
/// can no longer assume it, and confirm it the way a client confirms it: `GetRole` reports
/// the document the role now carries.
async fn given_retargeted_trust(router: &MultiServiceRouter, case: &str, name: &str) {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": OTHER_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, updated) = iam(
        router,
        "UpdateAssumeRolePolicy",
        &[("RoleName", name), ("PolicyDocument", &trust)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateAssumeRolePolicy answered {status}: {updated}"
    );
    assert_ne!(
        OTHER_PRINCIPAL, SCHEDULER_SERVICE_PRINCIPAL,
        "case {case:?}: the retargeted principal must not be the scheduler's"
    );
    let (status, read) = iam(router, "GetRole", &[("RoleName", name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetRole answered {status}: {read}"
    );
    assert!(
        read.contains(OTHER_PRINCIPAL) && !read.contains(SCHEDULER_SERVICE_PRINCIPAL),
        "case {case:?}: expected {name:?} to trust {OTHER_PRINCIPAL:?} alone, got {read}"
    );
}

/// The schedule body a write states: one occurrence far enough ahead that nothing is
/// invoked while the suite runs, the target the row's role is about, and the members a
/// served update has to be seen to have applied.
fn schedule_body(target_arn: &str, role_arn: &str, description: &str, state: &str) -> Value {
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": state,
        "Description": description,
        "Target": {
            "Arn": target_arn,
            "RoleArn": role_arn,
            "Input": "{}",
        },
    })
}
