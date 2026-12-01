// SPDX-License-Identifier: CC0-1.0

//! The CONDITION an execution role's trust policy carries, decided for the schedule the
//! write is about: end to end over the wire through the real `MultiServiceRouter`, with
//! Amazon SQS and IAM mounted beside EventBridge Scheduler on ONE engine — so the trust
//! document is the very one `CreateRole` wrote.
//!
//! RULE: EventBridge Scheduler assumes a schedule's execution role ON BEHALF OF that
//! schedule's GROUP — the assume carries `aws:SourceArn`, whose value is the schedule
//! group's ARN, and `aws:SourceAccount`, the account the group belongs to — so a trust
//! statement's `Condition` is part of its grant and is decided per request under IAM's own
//! rules: each operator is applied on its own terms (`StringEquals` compares character for
//! character, so a value holding `*` matches nothing, while `ArnLike` and `StringLike` read
//! it as a wildcard), an explicit `Deny` refuses only the requests its own condition covers,
//! and a clause over a key the assume does not carry grants nothing. A write whose role the
//! scheduler cannot assume for that schedule is refused 400 `ValidationException` with the
//! fixed sentence
//! [`EXECUTION_ROLE_REFUSAL`](service_com_amazonaws_scheduler_awschronosservice::state::EXECUTION_ROLE_REFUSAL)
//! and stores nothing; a refused UPDATE leaves the stored schedule exactly as the last
//! accepted write left it.
//!
//! The rows span the class rather than one recorded case: they differ along the OPERATOR
//! the clause is written under, along the condition KEY it tests, along WHICH resource the
//! value names (this group, another group, the default group, a wildcard over the account's
//! groups), along the number of statements and their EFFECTS, and along whether the key is
//! one the assume carries at all.
//!
//! What a role has to trust in the first place — the service principal, and the refusals a
//! role this account does not hold earns — is `tests/all/execution_role_on_update.rs`.

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::{
    EXECUTION_ROLE_REFUSAL, SCHEDULER_SERVICE_PRINCIPAL,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, emulator, given_execution_role_for, given_queue, iam, schedule_read,
    scheduler, seconds_from_now, REGION,
};
use crate::wire_harness::{account_id, error_code, error_message};

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="CreateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The group the schedules below are written in — a NAMED group, so a trust scoped to the
/// default group is not the group these schedules belong to.
const GROUP: &str = "trust-orders";

/// Another group of the same account, for the rows whose trust is scoped somewhere else.
const OTHER_GROUP: &str = "trust-billing";

/// The group a schedule lands in when a write names none, which is also a group the rows
/// can scope a trust to without naming the group they write in.
const DEFAULT_GROUP: &str = "default";

/// The stem [`GROUP`] and [`OTHER_GROUP`] share, so one wildcard value covers both and a
/// row can tell an operator that reads `*` from one that does not.
const GROUP_STEM: &str = "trust-";

/// How far ahead the schedules below state their one occurrence: far enough that no
/// occurrence falls due while the suite writes and reads them, because what is asserted
/// here is the WRITE.
const OCCURRENCE_IN: u64 = 3_600;

/// A key the assume carries NO value for: EventBridge Scheduler presents the two
/// confused-deputy keys and nothing else, so a grant conditioned on an external id cannot
/// be shown to cover the assume.
const UNCARRIED_KEY: &str = "sts:ExternalId";

/// `arn:aws:scheduler:<region>:<account>:schedule-group/<name>` — the ARN of a schedule
/// group, which is the resource EventBridge Scheduler names as the source of the assume
/// it makes for a schedule in that group.
fn group_arn(name: &str) -> String {
    format!(
        "arn:aws:scheduler:{REGION}:{}:schedule-group/{name}",
        account_id()
    )
}

/// One trust statement granting the scheduler service principal the assume, carrying
/// `condition` as its `Condition` element (`None` for a statement with none).
fn allow(condition: Option<Value>) -> Value {
    statement("Allow", condition)
}

/// One trust statement of `effect` about that same principal and action.
fn statement(effect: &str, condition: Option<Value>) -> Value {
    let mut written = json!({
        "Effect": effect,
        "Principal": { "Service": SCHEDULER_SERVICE_PRINCIPAL },
        "Action": "sts:AssumeRole",
    });
    if let Some(condition) = condition {
        written["Condition"] = condition;
    }
    written
}

/// The trust document a row's role is created with: the statements it names, in the
/// envelope a client writes a trust policy in.
fn trust(statements: &[Value]) -> String {
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// One row: the trust statements the role carries, and whether EventBridge Scheduler can
/// assume it for a schedule in [`GROUP`].
struct Row {
    case: &'static str,
    statements: Vec<Value>,
    assumable: bool,
}

/// The table, built here because every value is an ARN of this account and Region.
fn rows() -> Vec<Row> {
    let account = account_id();
    // A wildcard over the account's schedule groups, which only an operator that reads
    // `*` as a wildcard can match.
    let wildcard = format!(
        "arn:aws:scheduler:{REGION}:{account}:schedule-group/{GROUP_STEM}*"
    );
    let on = |operator: &str, key: &str, value: &str| {
        Some(json!({ operator: { key: value } }))
    };
    vec![
        Row {
            case: "a grant with no condition at all",
            statements: vec![allow(None)],
            assumable: true,
        },
        Row {
            case: "StringEquals on the group's own ARN",
            statements: vec![allow(on(
                "StringEquals",
                "aws:SourceArn",
                &group_arn(GROUP),
            ))],
            assumable: true,
        },
        Row {
            case: "StringEquals on another group's ARN",
            statements: vec![allow(on(
                "StringEquals",
                "aws:SourceArn",
                &group_arn(OTHER_GROUP),
            ))],
            assumable: false,
        },
        Row {
            case: "StringEquals on the default group's ARN, for a schedule in a named group",
            statements: vec![allow(on(
                "StringEquals",
                "aws:SourceArn",
                &group_arn(DEFAULT_GROUP),
            ))],
            assumable: false,
        },
        Row {
            case: "StringEquals on a value holding a literal '*'",
            statements: vec![allow(on("StringEquals", "aws:SourceArn", &wildcard))],
            assumable: false,
        },
        Row {
            case: "ArnLike on that same value, where '*' IS a wildcard",
            statements: vec![allow(on("ArnLike", "aws:SourceArn", &wildcard))],
            assumable: true,
        },
        Row {
            case: "StringLike on that same value, where '*' is a wildcard too",
            statements: vec![allow(on("StringLike", "aws:SourceArn", &wildcard))],
            assumable: true,
        },
        Row {
            case: "ArnEquals on the group's own ARN",
            statements: vec![allow(on(
                "ArnEquals",
                "aws:SourceArn",
                &group_arn(GROUP),
            ))],
            assumable: true,
        },
        Row {
            case: "ArnLike on a wildcard over another group's schedules",
            statements: vec![allow(on(
                "ArnLike",
                "aws:SourceArn",
                &format!("arn:aws:scheduler:{REGION}:{account}:schedule-group/{OTHER_GROUP}*"),
            ))],
            assumable: false,
        },
        Row {
            case: "StringEquals on this account as the source account",
            statements: vec![allow(on("StringEquals", "aws:SourceAccount", account))],
            assumable: true,
        },
        Row {
            case: "StringEquals on another account as the source account",
            statements: vec![allow(on(
                "StringEquals",
                "aws:SourceAccount",
                "210987654321",
            ))],
            assumable: false,
        },
        Row {
            case: "both keys together, each naming this schedule's own source",
            statements: vec![allow(Some(json!({
                "StringEquals": {
                    "aws:SourceAccount": account,
                    "aws:SourceArn": group_arn(GROUP),
                },
            })))],
            assumable: true,
        },
        Row {
            case: "an account-wide grant with a Deny on ANOTHER group's ARN",
            statements: vec![
                allow(on("StringEquals", "aws:SourceAccount", account)),
                statement(
                    "Deny",
                    on("StringEquals", "aws:SourceArn", &group_arn(OTHER_GROUP)),
                ),
            ],
            assumable: true,
        },
        Row {
            case: "an account-wide grant with a Deny on THIS group's ARN",
            statements: vec![
                allow(on("StringEquals", "aws:SourceAccount", account)),
                statement(
                    "Deny",
                    on("StringEquals", "aws:SourceArn", &group_arn(GROUP)),
                ),
            ],
            assumable: false,
        },
        Row {
            case: "a grant conditioned on a key the assume carries no value for",
            statements: vec![allow(on("StringEquals", UNCARRIED_KEY, "a-shared-secret"))],
            assumable: false,
        },
    ]
}

/// A role whose trust policy carries `statements` and nothing else.
async fn given_role_trusting(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    statements: &[Value],
) -> String {
    let document = trust(statements);
    let (status, created) = iam(
        router,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &document)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole answered {status}: {created}"
    );
    format!("arn:aws:iam::{}:role/{name}", account_id())
}

/// The schedule body a write states: the GROUP the schedule belongs to (`GroupName` is a
/// body member of both writes, `smithy_query(query="operation",
/// operation="CreateSchedule")`), one occurrence far enough ahead that nothing is invoked
/// while the suite runs, the row's role, and a payload a refused update must be seen not to
/// have replaced.
fn schedule_body(target_arn: &str, role_arn: &str, input: &str) -> Value {
    json!({
        "GroupName": GROUP,
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "Target": {
            "Arn": target_arn,
            "RoleArn": role_arn,
            "Input": input,
        },
    })
}

/// Create the two groups the rows are scoped to.
async fn given_groups(router: &MultiServiceRouter) {
    for group in [GROUP, OTHER_GROUP] {
        let (status, created) =
            scheduler(router, "POST", &format!("/schedule-groups/{group}"), None).await;
        assert_eq!(
            status, 200,
            "the suite's group {group:?}: CreateScheduleGroup answered {status} {created}"
        );
    }
}

/// Every row: the CREATE is served exactly where the trust policy grants the assume
/// EventBridge Scheduler would make for a schedule in this group, and refused with the
/// execution-role sentence everywhere else — storing nothing, so the schedule the refused
/// create named neither resolves nor appears in the group's listing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_is_served_only_where_the_trust_grants_this_schedules_assume() {
    let emulator = emulator();
    given_groups(&emulator).await;
    let (_, target_arn) = given_queue(&emulator, "the suite", "trust-condition-target").await;
    let mut served: Vec<String> = Vec::new();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let role = given_role_trusting(
            &emulator,
            case,
            &format!("trust-create-role-{index}"),
            &row.statements,
        )
        .await;
        let name = format!("trust-create-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, "{}")),
        )
        .await;

        let (read_status, read) = schedule_read(&emulator, GROUP, &name).await;
        if row.assumable {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} {answered}"
            );
            assert_eq!(
                (read_status, read["Target"]["RoleArn"].as_str()),
                (200, Some(role.as_str())),
                "case {case:?}: expected the stored schedule to carry the row's role, got \
                 {read_status} {read}"
            );
            served.push(name);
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
        assert_eq!(
            read_status, 404,
            "case {case:?}: a refused create must store no schedule, got {read_status} {read}"
        );
    }

    // Nothing a refused create named is in the group either: the listing holds exactly the
    // schedules the served rows wrote.
    let (status, listed) = scheduler(
        &emulator,
        "GET",
        &format!("/schedules?ScheduleGroup={GROUP}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "ListSchedules answered {status} {listed}");
    let mut held: Vec<String> = listed["Schedules"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|schedule| schedule["Name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    held.sort();
    let mut expected = served.clone();
    expected.sort();
    assert_eq!(
        held, expected,
        "case the group's listing: expected exactly the served rows' schedules, got {listed}"
    );
}

/// Every row: the UPDATE resolves the role the same way, so it is served exactly where the
/// create is — and a refused update leaves the whole stored configuration, down to the
/// payload and the last-modification instant, as the accepted write left it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_is_served_only_where_the_trust_grants_this_schedules_assume() {
    let emulator = emulator();
    given_groups(&emulator).await;
    let (_, target_arn) = given_queue(&emulator, "the suite", "trust-update-target").await;
    // The role every row's schedule is created with: one whose trust carries no condition,
    // so what each row changes is only the role the update states.
    let original =
        given_execution_role_for(&emulator, "the suite", "trust-update-original", &[&target_arn])
            .await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("trust-update-{index}");
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &original, "{\"first\":true}")),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );
        let (status, before) = schedule_read(&emulator, GROUP, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {before}"
        );

        let role = given_role_trusting(
            &emulator,
            case,
            &format!("trust-update-role-{index}"),
            &row.statements,
        )
        .await;
        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, "{\"second\":true}")),
        )
        .await;
        let (read_status, after) = schedule_read(&emulator, GROUP, &name).await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: GetSchedule answered {read_status} {after}"
        );
        if row.assumable {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to be served, got {status} {answered}"
            );
            assert_eq!(
                (
                    after["Target"]["RoleArn"].as_str(),
                    after["Target"]["Input"].as_str()
                ),
                (Some(role.as_str()), Some("{\"second\":true}")),
                "case {case:?}: expected the update's own configuration, got {after}"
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
        assert_eq!(
            (
                after["Target"]["RoleArn"].as_str(),
                after["Target"]["Input"].as_str(),
                after["ScheduleExpression"].as_str(),
                after["LastModificationDate"].as_f64(),
            ),
            (
                before["Target"]["RoleArn"].as_str(),
                before["Target"]["Input"].as_str(),
                before["ScheduleExpression"].as_str(),
                before["LastModificationDate"].as_f64(),
            ),
            "case {case:?}: a refused update must change nothing, got {after} after {before}"
        );
    }
}
