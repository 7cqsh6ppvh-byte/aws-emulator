// SPDX-License-Identifier: CC0-1.0

//! A `Target.RoleArn` that no role of this account could ever be held under, driven over the
//! real `MultiServiceRouter` with IAM mounted beside EventBridge Scheduler on ONE engine, so
//! the role is resolved against the very records `CreateRole` wrote.
//!
//! RULE: EventBridge Scheduler resolves a schedule's execution role on every write that hands
//! it one, and refuses the write with 400 `ValidationException` and the fixed sentence `The
//! execution role you provide must allow AWS EventBridge Scheduler to assume the role.`
//! unless IAM answers with a role whose trust policy grants the scheduler the assume. The
//! answer that matters is IAM's: a role name IAM itself will not take — one past the length
//! IAM holds a role name under, or built from characters a role name may not carry — names no
//! role of any account, so it is as unassumable as one that was never created, and the write
//! is refused rather than stored. `Target$RoleArn` is `@length 1..1600` with `@pattern
//! ^arn:aws(-[a-z]+)?:iam::\d{12}:role\/[\w+=,.@\/-]+$`
//! (`smithy_query(query="shape", shape="com.amazonaws.scheduler#RoleArn")`), so an ARN of
//! 1600 characters passes the boundary and reaches this resolution. Only a failure to ASK IAM
//! at all leaves the gate with nothing to decide on, which is why the suites that mount no IAM
//! see no refusal.
//!
//! The rows span the class rather than the one recorded request: the ARN at the member's own
//! maximum length, one far inside it but still past what IAM holds a role name under, a name
//! IAM holds no role under at all, a role under a path, and — as the control that this
//! resolution is not simply refusing everything — a role this account really holds and really
//! trusts the scheduler, which the same write path stores and `GetSchedule` reads back.
//!
//! Nothing a refused write names is stored: `GetSchedule` reports the schedule missing by
//! name, and a refused UPDATE leaves the stored schedule on the role the last accepted write
//! left on it.

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::EXECUTION_ROLE_REFUSAL;
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{emulator, given_execution_role_granting, scheduler};
use crate::wire_harness::{account_id, error_code, error_message};

/// The longest a `Target$RoleArn` may be (`RoleArn` `@length 1..1600`).
const ROLE_ARN_MAXIMUM: usize = 1600;

/// The longest a role name IAM takes (`iam#roleNameType` `@length 1..64`), which is what
/// makes every padded ARN below name no role IAM could hold.
const IAM_ROLE_NAME_MAXIMUM: usize = 64;

/// The queue the schedules below deliver to — named, not created: what is asserted here is
/// the WRITE, which resolves the role before anything about the target's own resource.
fn queue_arn() -> String {
    format!("arn:aws:sqs:eu-west-2:{}:nightly", account_id())
}

/// A role ARN of this account whose name is `name`.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", account_id())
}

/// A role ARN of this account padded to exactly `length` characters, which is inside the
/// member's own `@length` and `@pattern` and names a role no IAM holds.
fn padded_role_arn(length: usize) -> String {
    let prefix = role_arn("");
    assert!(
        length > prefix.len(),
        "a padded role ARN is longer than the prefix every role ARN of this account carries"
    );
    format!("{prefix}{}", "p".repeat(length - prefix.len()))
}

/// A write body whose target names `role_arn`.
fn body(role_arn: &str) -> Value {
    json!({
        "ScheduleExpression": "rate(1 day)",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "DISABLED",
        "Target": { "Arn": queue_arn(), "RoleArn": role_arn }
    })
}

/// The role `GetSchedule` reports for the schedule `name`, or `None` for one this service
/// does not hold.
async fn stored_role(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let (status, read) = scheduler(router, "GET", &format!("/schedules/{name}"), None).await;
    (status == 200).then(|| read["Target"]["RoleArn"].as_str().unwrap_or_default().to_string())
}

#[tokio::test]
async fn a_role_iam_could_not_hold_is_refused_on_both_writes() {
    let router = emulator();
    // The control role, and the schedule a refused update is applied to: both are what make
    // the refusals below statements about the role rather than about this write path.
    let assumable = given_execution_role_granting(
        &router,
        "the control role",
        "nightly-delivery",
        &[("sqs:SendMessage", &queue_arn())],
    )
    .await;
    let held = "held.role";
    let (status, answer) = scheduler(
        &router,
        "POST",
        &format!("/schedules/{held}"),
        Some(body(&assumable)),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: a create naming the control role must be served, got {status} {answer}"
    );

    // (case, the role the write names, whether the write is served)
    let rows: Vec<(String, String, bool)> = vec![
        (
            "a role ARN at the member's own maximum length".to_string(),
            padded_role_arn(ROLE_ARN_MAXIMUM),
            false,
        ),
        (
            "a role ARN one character past what IAM holds a role name under".to_string(),
            padded_role_arn(role_arn("").len() + IAM_ROLE_NAME_MAXIMUM + 1),
            false,
        ),
        (
            "a role name IAM would take, under which this account holds nothing".to_string(),
            role_arn("not-a-role-here"),
            false,
        ),
        (
            "a role under a path, which this account holds nothing under either".to_string(),
            role_arn("service-role/not-a-role-here"),
            false,
        ),
        (
            "the control: a role this account holds and that trusts the scheduler".to_string(),
            assumable.clone(),
            true,
        ),
    ];

    for (index, (case, role, served)) in rows.iter().enumerate() {
        let name = format!("role-{index}");
        let (status, answer) = scheduler(
            &router,
            "POST",
            &format!("/schedules/{name}"),
            Some(body(role)),
        )
        .await;
        if *served {
            assert_eq!(
                status, 200,
                "case {case:?}: CreateSchedule must be served, got {status} {answer}"
            );
            let stored = stored_role(&router, &name).await;
            assert_eq!(
                stored.as_deref(),
                Some(role.as_str()),
                "case {case:?}: expected the role read back, got {stored:?}"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "ValidationException"),
            "case {case:?}: CreateSchedule must refuse it 400 ValidationException, got \
             {status} {answer}"
        );
        assert_eq!(
            error_message(&answer),
            EXECUTION_ROLE_REFUSAL,
            "case {case:?}: expected {EXECUTION_ROLE_REFUSAL:?}, got {:?}",
            error_message(&answer)
        );
        let stored = stored_role(&router, &name).await;
        assert!(
            stored.is_none(),
            "case {case:?}: a refused create stores nothing, got {stored:?}"
        );

        // The same rule on the other write path: an update that would MOVE the stored
        // schedule onto that role is refused and leaves the role it already carries.
        let (status, answer) = scheduler(
            &router,
            "PUT",
            &format!("/schedules/{held}"),
            Some(body(role)),
        )
        .await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "ValidationException"),
            "case {case:?}: UpdateSchedule must refuse it 400 ValidationException, got \
             {status} {answer}"
        );
        assert_eq!(
            error_message(&answer),
            EXECUTION_ROLE_REFUSAL,
            "case {case:?}: expected the same sentence from the update, got {:?}",
            error_message(&answer)
        );
        let stored = stored_role(&router, held).await;
        assert_eq!(
            stored.as_deref(),
            Some(assumable.as_str()),
            "case {case:?}: a refused update leaves the stored role alone, got {stored:?}"
        );
    }
}
