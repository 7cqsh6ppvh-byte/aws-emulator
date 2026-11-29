// SPDX-License-Identifier: CC0-1.0

//! WHO MAY HAND Systems Manager a role to run a maintenance window task as.
//!
//! RULE under test: **a write that states a `ServiceRoleArn` for a maintenance window task
//! asks for `iam:PassRole` on that role beside its own action, so a caller whose
//! identity-based policies do not allow it to pass that role is refused
//! `AccessDeniedException` (HTTP 400) naming the principal, `iam:PassRole`, the role the
//! request named and the rule that withheld the grant — and nothing is written — while a
//! caller a readable document allows is served, and one an explicit `Deny` covers is refused
//! however much else it is allowed.** The role is the value the REQUEST carried, so a grant
//! scoped to one role covers that role alone and the decision does not depend on whether the
//! role exists.
//!
//! Why it matters beyond the refusal itself: the role a window task runs as is what that
//! task's work is authorized against, so a caller that could attach any role could run work
//! with permissions it does not hold. `iam:PassRole` is the grant that bounds exactly that,
//! and an emulator that serves such a registration reports success for a privilege escalation
//! AWS refuses.
//!
//! Every case goes through the front door: `AmazonSSM.<Operation>` over `awsJson1_1`, signed
//! with the access key id of the principal under test, with the roles and their policies made
//! through IAM's own `awsQuery` operations and the sessions minted by STS's `AssumeRole` — so
//! the documents this service reads are the ones those services wrote.
//!
//! The rows differ along what the rule generalises over: WHICH write states the role (the
//! register and the update), what the principal's policy says about `iam:PassRole` (nothing,
//! the action on the role named, the action on another role, the action on every resource, and
//! an explicit deny on top of a grant of everything), WHICH role the request hands over, and —
//! in the second test — the KIND of principal and a write that hands over no role at all.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::just_in_time_node_access::{assumed_role, call_as, emulator, Principal};
use crate::parameter_store::{call, error_code, error_message, ACCOUNT, REGION};

/// The access key id the account's own published credential presents: neither IAM nor STS
/// holds a record for it, so it resolves to the account's ambient identity, which carries no
/// identity-based policy and is therefore the caller the setup calls are made as.
const ACCOUNT_KEY: &str = "AKIDTEST";

/// The IAM action a caller performs when it hands a role over, which the refusals below name.
const PASS_ROLE: &str = "iam:PassRole";

/// A state machine ARN for a `STEP_FUNCTIONS` task to name: "Maintenance Window does not
/// validate the TaskArn when you register a task" (`MaintenanceWindowTask$TaskArn`), so the
/// value only has to be the ARN of one.
const TASK_ARN: &str = "arn:aws:states:us-west-2:123456789012:stateMachine:ssm-probe";

/// The ARN of the role `name` names in this account — the value a request hands over, written
/// out here independently of the service.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// A document allowing every action of this service, and `PASS_ROLE` on `resource` when one is
/// given: the grant a caller that may register window tasks with that role carries.
fn allow_passing(resource: Option<&str>) -> String {
    let mut statements = vec![json!({"Effect": "Allow", "Action": "ssm:*", "Resource": "*"})];
    if let Some(resource) = resource {
        statements.push(json!({"Effect": "Allow", "Action": PASS_ROLE, "Resource": resource}));
    }
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// The same grant of everything with an explicit deny of `PASS_ROLE` on top of it.
fn deny_passing() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {"Effect": "Allow", "Action": ["ssm:*", PASS_ROLE], "Resource": "*"},
            {"Effect": "Deny", "Action": PASS_ROLE, "Resource": "*"},
        ],
    })
    .to_string()
}

/// What the rule says about one principal handing over one role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decided {
    /// A readable document allows the pass (or there is no document to bound the caller by).
    Served,
    /// No readable document states the action on that role: IAM's default deny.
    NoGrant,
    /// A readable document DENIES it explicitly.
    ExplicitDeny,
}

/// The sentence a refusal carries: IAM's own wording, with the clause of the rule that
/// withheld the grant at the end.
fn not_authorized(principal: &str, resource: &str, decided: Decided) -> String {
    let reason = match decided {
        Decided::NoGrant => format!("because no identity-based policy allows the {PASS_ROLE} action"),
        Decided::ExplicitDeny => "with an explicit deny in an identity-based policy".to_string(),
        Decided::Served => String::new(),
    };
    format!(
        "User: {principal} is not authorized to perform: {PASS_ROLE} on resource: {resource} \
         {reason}"
    )
}

/// Create a maintenance window named `slug` with the account's own credential — the caller the
/// decision cannot bound, so the seeding says nothing about any row — and answer its
/// `WindowId`.
async fn window(router: &MultiServiceRouter, case: &str, slug: &str) -> String {
    let (status, created) = call(
        router,
        "CreateMaintenanceWindow",
        &json!({
            "Name": format!("pass-role-{slug}"),
            "Schedule": "cron(0 8 * * ? *)",
            "Duration": 2,
            "Cutoff": 1,
            "AllowUnassociatedTargets": true,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the window must be created, got {status} {created}"
    );
    created["WindowId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create reports a WindowId, got {created}"))
        .to_string()
}

/// Register one task with `window_id` as the account's own credential, answering its
/// `WindowTaskId` — the task the UPDATE rows edit.
async fn seeded_task(router: &MultiServiceRouter, case: &str, window_id: &str) -> String {
    let (status, registered) = call(
        router,
        "RegisterTaskWithMaintenanceWindow",
        &json!({
            "WindowId": window_id,
            "TaskArn": TASK_ARN,
            "TaskType": "STEP_FUNCTIONS",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the task must be registered, got {status} {registered}"
    );
    registered["WindowTaskId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the register reports a WindowTaskId, got {registered}")
        })
        .to_string()
}

/// The tasks `window_id` holds, as the describe reports them.
async fn tasks(router: &MultiServiceRouter, case: &str, window_id: &str) -> Vec<Value> {
    let (status, listed) = call(
        router,
        "DescribeMaintenanceWindowTasks",
        &json!({ "WindowId": window_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the describe must succeed, got {status} {listed}"
    );
    listed["Tasks"].as_array().cloned().unwrap_or_default()
}

/// The role one task of `window_id` is held as running as.
async fn held_role(router: &MultiServiceRouter, case: &str, window_id: &str, task_id: &str) -> String {
    let (status, read) = call(
        router,
        "GetMaintenanceWindowTask",
        &json!({ "WindowId": window_id, "WindowTaskId": task_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read must succeed, got {status} {read}"
    );
    read["ServiceRoleArn"].as_str().unwrap_or_default().to_string()
}

/// RULE: both writes that state a `ServiceRoleArn` are decided against the caller's
/// `iam:PassRole` grant on the role they name, and a refused write changes nothing.
#[tokio::test]
async fn passing_a_window_task_role_is_decided_against_the_callers_pass_role_grant() {
    let router = emulator();
    let passed = role_arn("window-task-role");
    let elsewhere = role_arn("another-role");

    // (why, the window's name, the principal, the role the rows hand over, what the rule says)
    let rows: Vec<(&str, &str, Principal, &str, Decided)> = vec![
        (
            "a session allowed every action of this service and nothing of IAM's",
            "no-grant",
            assumed_role(&router, "pass-role-no-grant", Some(&allow_passing(None))).await,
            passed.as_str(),
            Decided::NoGrant,
        ),
        (
            "a session allowed to pass the role it hands over",
            "granted",
            assumed_role(
                &router,
                "pass-role-granted",
                Some(&allow_passing(Some(&passed))),
            )
            .await,
            passed.as_str(),
            Decided::Served,
        ),
        (
            "a session allowed to pass ANOTHER role only",
            "elsewhere",
            assumed_role(
                &router,
                "pass-role-elsewhere",
                Some(&allow_passing(Some(&elsewhere))),
            )
            .await,
            passed.as_str(),
            Decided::NoGrant,
        ),
        (
            "a session allowed to pass any role",
            "any",
            assumed_role(&router, "pass-role-any", Some(&allow_passing(Some("*")))).await,
            elsewhere.as_str(),
            Decided::Served,
        ),
        (
            "a session allowed everything with an explicit deny of the pass",
            "denied",
            assumed_role(&router, "pass-role-denied", Some(&deny_passing())).await,
            passed.as_str(),
            Decided::ExplicitDeny,
        ),
    ];

    for (why, slug, principal, role, decided) in &rows {
        let window_id = window(&router, why, slug).await;
        let seeded = seeded_task(&router, why, &window_id).await;
        let seeded_role = held_role(&router, why, &window_id, &seeded).await;

        // The register, which mints a task of its own...
        let case = format!("{why}, the register");
        let (status, body) = call_as(
            &router,
            &principal.access_key_id,
            REGION,
            "RegisterTaskWithMaintenanceWindow",
            &json!({
                "WindowId": window_id,
                "TaskArn": TASK_ARN,
                "TaskType": "STEP_FUNCTIONS",
                "ServiceRoleArn": role,
            }),
        )
        .await;
        if *decided == Decided::Served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the allowed caller's register to be served, got \
                 {status} {body}"
            );
            let minted = body["WindowTaskId"].as_str().unwrap_or_default().to_string();
            assert_eq!(
                held_role(&router, &case, &window_id, &minted).await,
                *role,
                "case {case:?}: expected the task to run as the role the register passed"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "AccessDeniedException"),
                "case {case:?}: expected the register to be refused, got {status} {body}"
            );
            assert_eq!(
                error_message(&body),
                not_authorized(&principal.arn, role, *decided),
                "case {case:?}: expected IAM's own sentence about the pass, got {body}"
            );
            // Nothing was written: the window still holds only the seeded task.
            let held = tasks(&router, &case, &window_id).await;
            assert_eq!(
                held.len(),
                1,
                "case {case:?}: expected the refused register to mint no task, got {held:?}"
            );
        }

        // ...and the update, which edits the task the seeding registered.
        let case = format!("{why}, the update");
        let (status, body) = call_as(
            &router,
            &principal.access_key_id,
            REGION,
            "UpdateMaintenanceWindowTask",
            &json!({
                "WindowId": window_id,
                "WindowTaskId": seeded,
                "ServiceRoleArn": role,
            }),
        )
        .await;
        if *decided == Decided::Served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the allowed caller's update to be served, got {status} \
                 {body}"
            );
            assert_eq!(
                held_role(&router, &case, &window_id, &seeded).await,
                *role,
                "case {case:?}: expected the task to run as the role the update passed"
            );
        } else {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "AccessDeniedException"),
                "case {case:?}: expected the update to be refused, got {status} {body}"
            );
            assert_eq!(
                error_message(&body),
                not_authorized(&principal.arn, role, *decided),
                "case {case:?}: expected IAM's own sentence about the pass, got {body}"
            );
            assert_eq!(
                held_role(&router, &case, &window_id, &seeded).await,
                seeded_role,
                "case {case:?}: expected the refused update to leave the task's role alone"
            );
        }
    }
}

/// RULE: the decision is about a role the request HANDS OVER, so a write that states none asks
/// for no such grant — and a caller the identity-based decision cannot bound is served either
/// way.
#[tokio::test]
async fn a_write_that_hands_over_no_role_asks_for_no_pass() {
    let router = emulator();
    let window_id = window(&router, "no-role", "no-role").await;
    let seeded = seeded_task(&router, "no-role", &window_id).await;

    // (case, the access key id the write is signed with)
    let callers: [(&str, Principal); 2] = [
        (
            "the account's own published credential, which holds no identity policy",
            Principal {
                access_key_id: ACCOUNT_KEY.to_string(),
                arn: format!("arn:aws:iam::{ACCOUNT}:root"),
            },
        ),
        (
            "a session allowed this service's actions and nothing of IAM's",
            assumed_role(&router, "no-role-passed", Some(&allow_passing(None))).await,
        ),
    ];

    for (case, principal) in &callers {
        let (status, body) = call_as(
            &router,
            &principal.access_key_id,
            REGION,
            "RegisterTaskWithMaintenanceWindow",
            &json!({
                "WindowId": window_id,
                "TaskArn": TASK_ARN,
                "TaskType": "STEP_FUNCTIONS",
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a register handing over no role to be served, got {status} \
             {body}"
        );
        let (status, body) = call_as(
            &router,
            &principal.access_key_id,
            REGION,
            "UpdateMaintenanceWindowTask",
            &json!({
                "WindowId": window_id,
                "WindowTaskId": seeded,
                "Description": format!("edited by {case}"),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected an update handing over no role to be served, got {status} \
             {body}"
        );
    }

    // And the account's own credential may hand a role over, because nothing the
    // identity-based decision reads bounds it.
    let (status, body) = call(
        &router,
        "RegisterTaskWithMaintenanceWindow",
        &json!({
            "WindowId": window_id,
            "TaskArn": TASK_ARN,
            "TaskType": "STEP_FUNCTIONS",
            "ServiceRoleArn": role_arn("ambient-passed"),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the account's own credential to pass a role, got {status} {body}"
    );
}
