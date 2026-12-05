// SPDX-License-Identifier: CC0-1.0

//! WHERE a schedule's execution role is resolved: end to end over the wire through the
//! real `MultiServiceRouter`, with Amazon SQS and IAM mounted beside EventBridge
//! Scheduler on ONE engine, so the role is resolved against the very records `CreateRole`
//! and `DeleteRole` wrote.
//!
//! RULE: `Target.RoleArn` is "the IAM role that EventBridge Scheduler will use for this
//! target when the schedule is invoked", and EventBridge Scheduler resolves it on every
//! write that HANDS the service a role — a create, and an update stating a role differing
//! from the one the schedule already carries — so such a write naming a role this account
//! does not hold, or one whose trust policy does not admit the scheduler service
//! principal, is refused with 400 `ValidationException` and the fixed sentence
//! [`EXECUTION_ROLE_REFUSAL`]; the role is taken up again at each occurrence. A refused
//! update changes nothing: the schedule keeps the whole configuration the last ACCEPTED
//! write left on it. And the recovery for a schedule whose role has gone is still open,
//! because an update naming a role the scheduler CAN assume is served: that is the write
//! that re-points it at a live role. An update that re-states the role the schedule
//! already carries is served whatever became of that role, which is the other half of the
//! same rule and is asserted over its own class of inputs in
//! `tests/all/unchanged_execution_role_on_update.rs`.
//!
//! The rows span the class rather than one recorded case: they differ along WHY the role
//! an update states cannot be assumed — this account holds no such role, holds none under
//! the path the ARN names, the role is another account's (which this account's Scheduler
//! cannot assume at all), the role exists here but trusts a different service, and the
//! role the schedule was created with was DELETED afterwards (which no update MOVES the
//! schedule onto, so only a create resolves it) — and the last row is the control that an
//! assumable role is applied by the same path.
//!
//! What the CALLER must be allowed in order to hand over a role at all (`iam:PassRole`),
//! and the create's own refusal in full, are `tests/all/pass_role_authorization.rs`.

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::{
    EXECUTION_ROLE_REFUSAL, SCHEDULER_SERVICE_PRINCIPAL,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, emulator, given_execution_role_for, given_queue, iam, schedule_read,
    scheduler, seconds_from_now,
};
use crate::wire_harness::{account_id, error_code, error_message, xml_text};

/// The group a schedule lands in when the write names none.
const DEFAULT_GROUP: &str = "default";

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="UpdateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// Another account's id, used for the row whose role is not this account's: twelve digits,
/// as `Target$RoleArn`'s `@pattern` requires (`::\d{12}:role\/`), and not this emulator's.
const OTHER_ACCOUNT: &str = "210987654321";

/// A service principal that is NOT the scheduler's, for the row whose role exists here and
/// trusts something else.
const OTHER_PRINCIPAL: &str = "events.amazonaws.com";

/// The name of the inline policy `given_execution_role_for` writes on a role, which has to
/// be removed before IAM will delete the role ("you must remove the policy ... before you
/// can delete the role").
const ROLE_POLICY_NAME: &str = "invoke-the-target";

/// The code IAM answers a reader of a role it does not hold with, which is how the
/// deleted-role row confirms the role is really gone rather than merely propagating.
const NO_SUCH_ENTITY: &str = "NoSuchEntity";

/// The description every row's schedule is CREATED with, and the one a served update has
/// to replace.
const ORIGINAL_DESCRIPTION: &str = "original-desc";

/// How far ahead the schedules below state their one occurrence: far enough that no
/// occurrence of them falls due while the suite is writing and reading them, because what
/// is asserted here is the WRITE and not a delivery.
const OCCURRENCE_IN: u64 = 3_600;

/// WHERE the role an update states comes from. Shared with the suite that watches what a
/// refused update leaves a DELIVERING schedule on
/// (`tests/all/refused_update_leaves_the_live_series.rs`), so the classes of role a write
/// cannot be served for are enumerated once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// An ARN of this account naming a role nothing created.
    Absent,
    /// An ARN of this account naming a role under a PATH, which this account holds no
    /// role under either.
    AbsentUnderAPath,
    /// A well-formed role ARN of another account.
    OtherAccount,
    /// A role this account holds whose trust policy names another service.
    TrustsAnotherService,
    /// The role the schedule was CREATED with, deleted from IAM afterwards: the dangling
    /// reference a client has to be able to update its way off.
    DeletedAfterCreate,
    /// A role this account holds that trusts the scheduler.
    Assumable,
}

/// One row: the role the write states, and whether that write is served — which is the
/// same question on a create and on an update that MOVES the schedule onto the role, and a
/// different one for the role the schedule already carries, which an update re-states
/// rather than hands over.
struct Row {
    case: &'static str,
    role: Role,
    /// Whether an UPDATE stating this role is served.
    update_served: bool,
    /// Whether a CREATE stating it is served.
    create_served: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a role this account does not hold",
        role: Role::Absent,
        update_served: false,
        create_served: false,
    },
    Row {
        case: "a role under a path this account holds nothing under",
        role: Role::AbsentUnderAPath,
        update_served: false,
        create_served: false,
    },
    Row {
        case: "another account's role",
        role: Role::OtherAccount,
        update_served: false,
        create_served: false,
    },
    Row {
        case: "a role of this account that trusts another service",
        role: Role::TrustsAnotherService,
        update_served: false,
        create_served: false,
    },
    Row {
        // The update re-states the role the schedule already carries, so it moves the
        // schedule onto no role and nothing is resolved; a create of that same role hands
        // it over for the first time and is resolved.
        case: "the role the schedule was created with, since deleted",
        role: Role::DeletedAfterCreate,
        update_served: true,
        create_served: false,
    },
    Row {
        case: "a role of this account the scheduler may assume",
        role: Role::Assumable,
        update_served: true,
        create_served: true,
    },
];

/// Every row: the update is REFUSED where the role it states cannot be assumed — with the
/// modelled `ValidationException` and the fixed sentence, leaving the schedule exactly as
/// the create left it — and served where it can, and a schedule left on a role that has
/// gone can still be re-pointed at a live one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_resolves_the_role_it_states_and_is_refused_where_it_cannot_be_assumed() {
    let emulator = emulator();
    let (_, target_arn) = given_queue(&emulator, "the suite", "update-role-target").await;
    // The role every row's schedule is CREATED with, except the row whose own role is
    // deleted under it, which needs one of its own to delete.
    let original =
        given_execution_role_for(&emulator, "the suite", "original-role", &[&target_arn]).await;
    // The live role a schedule left on a dangling one is re-pointed at, which is the
    // recovery an update that is refused forecloses.
    let live = given_execution_role_for(&emulator, "the suite", "repointed-role", &[&target_arn])
        .await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let name = format!("role-update-{index}");
        let created_with = match row.role {
            Role::DeletedAfterCreate => {
                given_execution_role_for(
                    &emulator,
                    case,
                    &format!("deleted-after-create-{index}"),
                    &[&target_arn],
                )
                .await
            }
            _ => original.clone(),
        };
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(
                &target_arn,
                &created_with,
                ORIGINAL_DESCRIPTION,
                "DISABLED",
            )),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );

        let stated = match row.role {
            Role::DeletedAfterCreate => {
                let role_name = format!("deleted-after-create-{index}");
                given_deleted_role(&emulator, case, &role_name).await;
                created_with.clone()
            }
            other => role_of(&emulator, case, other, index, &target_arn).await,
        };
        let description = format!("updated-desc-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &stated, &description, "ENABLED")),
        )
        .await;
        if row.update_served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to be served, got {status} {answered}"
            );
            // What the update APPLIED is what a read reports: the role it stated beside the
            // rest of the configuration it carried.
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
                    Some("ENABLED"),
                ),
                "case {case:?}: expected the update's own configuration, got {read}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal, got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            EXECUTION_ROLE_REFUSAL,
            "case {case:?}: expected the execution-role sentence, got {answered}"
        );

        // A refused write changes nothing: the schedule still carries what the create left
        // on it, down to the state and the description the update would have replaced.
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
                Some(created_with.as_str()),
                Some(ORIGINAL_DESCRIPTION),
                Some("DISABLED"),
            ),
            "case {case:?}: expected the configuration the create left, got {read}"
        );

        // And the recovery is open: the update that re-points the schedule at a live role
        // is served, whatever became of the role it was created with.
        let repointed = format!("repointed-desc-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &live, &repointed, "ENABLED")),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the re-pointing update to be served, got {status} \
             {answered}"
        );
        let (status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        assert_eq!(
            (
                read["Target"]["RoleArn"].as_str(),
                read["Description"].as_str()
            ),
            (Some(live.as_str()), Some(repointed.as_str())),
            "case {case:?}: expected the schedule to be re-pointed at {live:?}, got {read}"
        );
    }
}

/// The other half of the same rule: a CREATE hands this service every role it states, so it
/// resolves each of them — every role an update is refused for is refused by a create too,
/// with the same modelled refusal and the same fixed sentence, and so is the role a
/// schedule already carries, which a create is handing over for the first time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_resolves_the_role_the_same_way_an_update_does() {
    let emulator = emulator();
    let (_, target_arn) = given_queue(&emulator, "the suite", "create-role-target").await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let stated = match row.role {
            Role::DeletedAfterCreate => {
                let role_name = format!("created-then-deleted-{index}");
                let arn =
                    given_execution_role_for(&emulator, case, &role_name, &[&target_arn]).await;
                given_deleted_role(&emulator, case, &role_name).await;
                arn
            }
            other => role_of(&emulator, case, other, index, &target_arn).await,
        };
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/role-create-{index}"),
            Some(schedule_body(
                &target_arn,
                &stated,
                ORIGINAL_DESCRIPTION,
                "ENABLED",
            )),
        )
        .await;
        if row.create_served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} {answered}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal, got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            EXECUTION_ROLE_REFUSAL,
            "case {case:?}: expected the execution-role sentence, got {answered}"
        );
    }
}

/// The role ARN one row's update states, created in IAM where the row needs a role to
/// exist.
pub(crate) async fn role_of(
    router: &MultiServiceRouter,
    case: &str,
    role: Role,
    index: usize,
    target_arn: &str,
) -> String {
    match role {
        Role::Absent => format!("arn:aws:iam::{}:role/never-created-{index}", account_id()),
        Role::AbsentUnderAPath => format!(
            "arn:aws:iam::{}:role/service-role/never-created-{index}",
            account_id()
        ),
        Role::OtherAccount => format!("arn:aws:iam::{OTHER_ACCOUNT}:role/elsewhere-{index}"),
        Role::TrustsAnotherService => {
            let name = format!("other-principal-{index}");
            let trust = json!({
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": OTHER_PRINCIPAL },
                    "Action": "sts:AssumeRole",
                }],
            })
            .to_string();
            let (status, created) = iam(
                router,
                "CreateRole",
                &[("RoleName", &name), ("AssumeRolePolicyDocument", &trust)],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: CreateRole answered {status}: {created}"
            );
            // The role exists, so what a create is refused by is the trust document alone
            // — which is why this row's role is not the scheduler's principal.
            assert_ne!(
                OTHER_PRINCIPAL, SCHEDULER_SERVICE_PRINCIPAL,
                "case {case:?}: the row's principal must not be the scheduler's"
            );
            format!("arn:aws:iam::{}:role/{name}", account_id())
        }
        // The row whose role is deleted under the schedule holds its own role, so it is
        // not built here.
        Role::DeletedAfterCreate | Role::Assumable => {
            given_execution_role_for(router, case, &format!("assumable-{index}"), &[target_arn])
                .await
        }
    }
}

/// Delete the role called `name` from IAM — its inline policy first, which IAM requires —
/// and confirm it is gone the way a client confirms it: `GetRole` answers `NoSuchEntity`.
///
/// Shared with the suite about the role an update RE-STATES
/// (`tests/all/unchanged_execution_role_on_update.rs`), so the removal of a schedule's own
/// execution role is spelled once.
pub(crate) async fn given_deleted_role(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, removed) = iam(
        router,
        "DeleteRolePolicy",
        &[("RoleName", name), ("PolicyName", ROLE_POLICY_NAME)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteRolePolicy answered {status}: {removed}"
    );
    let (status, deleted) = iam(router, "DeleteRole", &[("RoleName", name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteRole answered {status}: {deleted}"
    );
    let (status, read) = iam(router, "GetRole", &[("RoleName", name)]).await;
    assert_ne!(
        status, 200,
        "case {case:?}: expected IAM to hold no role {name:?}, got {read}"
    );
    assert_eq!(
        xml_text(&read, "Code").as_deref(),
        Some(NO_SUCH_ENTITY),
        "case {case:?}: expected IAM to report {NO_SUCH_ENTITY:?} for {name:?}, got {read}"
    );
}

/// The schedule body a write states: one occurrence far enough ahead that nothing is
/// invoked while the suite runs, the target the row's role is about, and the two members a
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
