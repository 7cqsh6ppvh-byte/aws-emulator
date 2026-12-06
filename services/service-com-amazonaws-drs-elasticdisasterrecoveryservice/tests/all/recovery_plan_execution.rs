// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for executing a DRS Recovery Plan: what a start persists,
//! which plans have an execution to start at all, which starts the service refuses, and
//! what an execution reads back as.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is asserted
//! is the wire behaviour (status, error code, JSON body), not a handler's Rust return
//! value. The harness (the router, `call_in`, `Answer`) is the one
//! `replication_configuration_template_lifecycle` builds; the engine it hands back is
//! read directly where a rule is about what the store holds (so "a refused start stored
//! nothing" is asserted against the store itself) and written directly in the one place
//! no implemented operation reaches: taking a step back OUT of a plan, which is what
//! leaves a plan holding only a timed pause.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! 1. A start on a plan that recovers something mints the execution's id and its ARN
//!    under the ARN of the plan it executes, persists the mode, the source servers and
//!    the tags the request supplied, stamps `startedAt` with the instant of the call,
//!    reports the execution in the non-terminal status it was accepted in, and is the
//!    execution `GetRecoveryPlanExecution` reads back — repeatedly and unchanged.
//! 2. A Recovery Plan orchestrates the recovery of source servers, and only a `SERVER`
//!    step recovers any, so a plan whose steps recover nothing has no execution to
//!    start: the start is refused with HTTP 400 `ValidationException` naming the plan,
//!    and stores nothing. The same plan, once it holds a `SERVER` step, is served.
//! 3. An ARN this account holds no plan for — one never minted, a stored plan's id under
//!    another Region, account or resource type, or a plan that has been deleted — is 404
//!    `ResourceNotFoundException` naming the plan the ARN addresses, and changes
//!    nothing. The same holds for an execution ARN nothing answers to.
//! 4. `clientToken` is modelled `@idempotencyToken`, so it names ONE request: a start
//!    repeating a token asking for the same thing reports the execution that token
//!    already began, and a start reusing it for anything else — another plan, another
//!    mode, other source servers or other tags — is 409 `ConflictException` and begins
//!    nothing.
//! 5. A plan cannot have more than one execution in a non-terminal status at a time: the
//!    next start while one is running is 409 `ConflictException` and stores nothing,
//!    another plan's start is served, and once the running execution has reached a
//!    terminal status the plan takes a new one.
//! 6. The transition to an execution's terminal status is owed by the CLOCK: it arrives
//!    without anyone polling for it, carries the `completedAt` and `errorDetail` of a
//!    finished execution, and a read neither brings it forward nor moves the execution.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::ops::types::RECOVERY_PLAN_EXECUTION_STATUS_VALUES;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::recovery_plan_executions::{
    is_terminal, no_server_steps_message, no_steps_message, not_performed,
    ARN_RESOURCE_PREFIX, SETTLES_AFTER, STATUS_CREATED, STATUS_FAILED,
};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::ComAmazonawsDrsElasticdisasterrecoveryserviceState as DrsState;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::SourceServerRecord;
use smithy_server_runtime::MultiServiceRouter;

use crate::recovery_plan_lifecycle::{arn_of, is_iso8601, not_found_message};
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine, Answer};

/// The Region most rows sign for. Rows that pin an ARN's Region segment sign for
/// others.
const REGION: &str = "eu-west-1";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`),
/// which every ARN it reports carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// How long a case waits for the transition the clock owes an execution before giving
/// up: far beyond the span the store owes it at, so a loaded machine is not a failure.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many Recovery Plan Executions the store holds, read straight off the engine:
/// what a refused start must leave untouched.
pub(crate) fn stored_executions(engine: &Arc<engine::InMemoryEngine>) -> usize {
    engine
        .state::<DrsState>()
        .lock()
        .recovery_plan_executions
        .len()
}

/// Move the instant the clock owes `execution_arn` its terminal status, by `offset` from
/// now, and answer nothing.
///
/// The store holds that instant rather than a timer, so a case about what an execution
/// in a given status does — a start refused while one is running, a start served once
/// none is — drives it here instead of waiting for a span to pass. The span itself is
/// exercised, unmoved, by `the_terminal_status_is_owed_by_the_clock`.
pub(crate) fn settle_in(
    engine: &Arc<engine::InMemoryEngine>,
    execution_arn: &str,
    offset: Duration,
) {
    let state = engine.state::<DrsState>();
    let mut store = state.lock();
    let execution = store
        .recovery_plan_executions
        .values_mut()
        .find(|execution| execution.arn == execution_arn)
        .unwrap_or_else(|| panic!("the execution {execution_arn} is stored"));
    execution.settles_at = SystemTime::now()
        .checked_add(offset)
        .unwrap_or_else(SystemTime::now);
}

/// The same, for an execution whose terminal status is already due.
pub(crate) fn settle_now(engine: &Arc<engine::InMemoryEngine>, execution_arn: &str) {
    settle_in(engine, execution_arn, Duration::ZERO);
}

/// A `SourceServerID` of this account: the model's pattern is `^s-[0-9a-zA-Z]{17}$`.
fn source_server_id(index: usize) -> String {
    format!("s-{index:0>17}")
}

/// Hold a source server in the store and answer its ARN.
///
/// A source server is registered by the replication agent, which this emulator does not
/// model, so the one way to hold one is to write the store directly — and a plan's
/// `SERVER` step names the servers it recovers by their ARNs, so the servers a step
/// names have to be servers the account holds.
fn register_source_server(
    engine: &Arc<engine::InMemoryEngine>,
    region: &str,
    index: usize,
) -> String {
    let id = source_server_id(index);
    let arn = ::engine::emulator_arn("drs", region, &format!("source-server/{id}"));
    let state = engine.state::<DrsState>();
    let mut store = state.lock();
    store.source_servers.insert(
        id.clone(),
        SourceServerRecord {
            source_server_id: id,
            arn: arn.clone(),
            ..SourceServerRecord::default()
        },
    );
    arn
}

/// A `SourceServerID` and a `RecoverySnapshotID` of this account, as
/// `StartRecoveryPlanExecutionRequest$sourceServers` carries them: the model gives them
/// the patterns `^s-[0-9a-zA-Z]{17}$` and `^pit-[0-9a-zA-Z]{17}$`.
fn execution_source_server(index: usize) -> Value {
    json!({
        "sourceServerID": source_server_id(index),
        "recoverySnapshotID": format!("pit-{index:0>17}"),
    })
}

/// Create a plan and answer the ARN it minted.
pub(crate) async fn create_plan(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let answer = call_in(router, region, "CreateRecoveryPlan", &json!({"name": name})).await;
    assert_eq!(
        answer.status, 201,
        "create plan {name:?}: expected 201, got {answer:?}"
    );
    arn_of(&answer)
}

/// Add a `SERVER` step — the step type that recovers source servers — to `plan_arn`,
/// recovering a source server this account holds.
pub(crate) async fn add_server_step(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    region: &str,
    plan_arn: &str,
) {
    let server = register_source_server(engine, region, 1);
    let answer = call_in(
        router,
        region,
        "CreateRecoveryPlanStep",
        &json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "Recover the web tier",
            "configuration": {"serverStepConfiguration": {
                "servers": [{"serverArn": server}],
            }},
        }),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "add a SERVER step to {plan_arn}: expected 201, got {answer:?}"
    );
}

/// Add a `WAIT` step — a timed pause, which recovers nothing — to `plan_arn`.
async fn add_wait_step(router: &MultiServiceRouter, region: &str, plan_arn: &str) {
    let answer = call_in(
        router,
        region,
        "CreateRecoveryPlanStep",
        &json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "Pause before the db tier",
            "configuration": {"waitStepConfiguration": {"waitDurationMinutes": 5}},
        }),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "add a WAIT step to {plan_arn}: expected 201, got {answer:?}"
    );
}

/// A plan holding exactly one step, a timed pause.
///
/// A WAIT step cannot be created in the first position of a plan, and the operation that
/// takes a step back out of one is not written yet, so this composition is reached by
/// building the plan through the API and then removing its first step from the store
/// directly — the state a step deletion would leave behind.
async fn plan_holding_only_a_wait_step(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) -> String {
    let plan_arn = create_plan(router, REGION, name).await;
    add_server_step(router, engine, REGION, &plan_arn).await;
    add_wait_step(router, REGION, &plan_arn).await;
    {
        let state = engine.state::<DrsState>();
        let mut store = state.lock();
        let plan = store
            .recovery_plans
            .values_mut()
            .find(|plan| plan.arn == plan_arn)
            .unwrap_or_else(|| panic!("the plan {plan_arn} just created is stored"));
        plan.steps.remove(0);
        assert_eq!(
            plan.steps.len(),
            1,
            "a plan holding only a WAIT step has exactly that one step"
        );
    }
    plan_arn
}

/// `POST /StartRecoveryPlanExecution` with `body`.
async fn start(router: &MultiServiceRouter, region: &str, body: &Value) -> Answer {
    call_in(router, region, "StartRecoveryPlanExecution", body).await
}

/// Start an execution of `plan_arn` in `mode`, with `extra` merged over the request.
pub(crate) async fn start_plan(
    router: &MultiServiceRouter,
    region: &str,
    plan_arn: &str,
    mode: &str,
    extra: &[(&str, Value)],
) -> Answer {
    let mut body = json!({"recoveryPlanArn": plan_arn, "mode": mode});
    for (name, value) in extra {
        body[*name] = value.clone();
    }
    start(router, region, &body).await
}

/// Read an execution back by its ARN.
pub(crate) async fn get_execution(
    router: &MultiServiceRouter,
    region: &str,
    execution_arn: &str,
) -> Answer {
    call_in(
        router,
        region,
        "GetRecoveryPlanExecution",
        &json!({"recoveryPlanExecutionArn": execution_arn}),
    )
    .await
}

/// The `recoveryPlanExecution` structure of a start or a read.
pub(crate) fn execution_of(answer: &Answer) -> &Value {
    answer
        .member("recoveryPlanExecution")
        .unwrap_or_else(|| panic!("expected a recoveryPlanExecution member, got {answer:?}"))
}

/// A string member of a reported execution.
pub(crate) fn member(execution: &Value, name: &str) -> String {
    execution
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The ARN a reported execution carries.
fn execution_arn_of(answer: &Answer) -> String {
    let arn = member(execution_of(answer), "recoveryPlanExecutionArn");
    assert!(
        !arn.is_empty(),
        "expected a recoveryPlanExecutionArn, got {answer:?}"
    );
    arn
}

/// The message an answer carries, for an assertion that names the case.
fn message_of(answer: &Answer) -> String {
    answer
        .member("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Whether `value` is an execution id as this service mints one: the prefix it spells
/// every execution id with, then 17 alphanumerics — the same `<prefix>-<17 base-62
/// characters>` width every id of this service carries.
fn is_execution_id(value: &str) -> bool {
    let Some(suffix) = value.strip_prefix("exec-") else {
        return false;
    };
    suffix.len() == 17 && suffix.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Read `execution_arn` until it reports `want`, or until the generous
/// [`TRANSITION_DEADLINE`] passes. The transition is owed by the CLOCK, not by the
/// poll: it arrives without anyone looking.
async fn poll_until_status(
    router: &MultiServiceRouter,
    execution_arn: &str,
    want: &str,
) -> Answer {
    let deadline = std::time::Instant::now() + TRANSITION_DEADLINE;
    loop {
        let answer = get_execution(router, REGION, execution_arn).await;
        assert_eq!(
            answer.status, 200,
            "polling {execution_arn} for {want}: expected 200, got {answer:?}"
        );
        if member(execution_of(&answer), "status") == want {
            return answer;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{execution_arn} never reached {want} within {TRANSITION_DEADLINE:?}, \
             last answer {answer:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the start table: the members a start names beyond the plan it executes,
/// and the Region it is signed for.
struct Started {
    case: &'static str,
    region: &'static str,
    mode: &'static str,
    /// Members merged over `recoveryPlanArn` and `mode` in the request body.
    extra: Vec<(&'static str, Value)>,
}

impl Started {
    fn new(
        case: &'static str,
        region: &'static str,
        mode: &'static str,
        extra: Vec<(&'static str, Value)>,
    ) -> Self {
        Self {
            case,
            region,
            mode,
            extra,
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 1 — a start persists the execution, and a read reports it unchanged
// ---------------------------------------------------------------------------

/// Every start reports an execution built from the request, the store and the clock, the
/// store keeps it, and `GetRecoveryPlanExecution` reads the SAME execution back twice.
/// The rows differ along what the rule generalises over: the Region signed for, the
/// mode, whether tags are absent, empty or several, and whether the start names no
/// source server, one, or several.
#[tokio::test]
async fn a_started_execution_is_stored_and_read_back_unchanged() {
    let (router, engine) = drs_with_engine();
    // The source servers whose snapshots the rows below name: a start names servers the
    // account holds.
    for index in 1..=4 {
        register_source_server(&engine, REGION, index);
    }

    let rows = [
        Started::new("a DRILL with nothing else named", REGION, "DRILL", vec![]),
        Started::new(
            "a RECOVERY with nothing else named",
            REGION,
            "RECOVERY",
            vec![],
        ),
        Started::new(
            "tags named on the execution",
            REGION,
            "DRILL",
            vec![("tags", json!({"env": "test", "owner": "dr-team"}))],
        ),
        Started::new(
            "an empty tag set named",
            REGION,
            "RECOVERY",
            vec![("tags", json!({}))],
        ),
        Started::new(
            "one source server with its snapshot",
            REGION,
            "DRILL",
            vec![("sourceServers", json!([execution_source_server(1)]))],
        ),
        Started::new(
            "several source servers with their snapshots",
            REGION,
            "RECOVERY",
            vec![(
                "sourceServers",
                json!([
                    execution_source_server(2),
                    execution_source_server(3),
                    execution_source_server(4),
                ]),
            )],
        ),
        Started::new(
            "an empty source server list",
            REGION,
            "DRILL",
            vec![("sourceServers", json!([]))],
        ),
        Started::new(
            "another Region signed for",
            "us-west-2",
            "RECOVERY",
            vec![("tags", json!({"env": "prod"}))],
        ),
    ];

    for (index, row) in rows.iter().enumerate() {
        let Started {
            case,
            region,
            mode,
            extra,
        } = row;
        // One plan per row: a plan takes one execution at a time (rule 5), so each row
        // executes a plan of its own.
        let plan_arn = create_plan(&router, region, &format!("Plan {index}")).await;
        add_server_step(&router, &engine, region, &plan_arn).await;

        let answer = start_plan(&router, region, &plan_arn, mode, extra).await;
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected 201, got {answer:?}"
        );
        let started = execution_of(&answer).clone();

        // The execution's ARN is this service's ARN for an execution under the Region
        // and account of the plan it executes, so it reads back to the same account's
        // store — and the plan it executes is reported beside it.
        let execution_arn = member(&started, "recoveryPlanExecutionArn");
        let suffix = execution_arn
            .strip_prefix(&format!(
                "arn:aws:drs:{region}:{ACCOUNT}:{ARN_RESOURCE_PREFIX}"
            ))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected an execution ARN of {region}, \
                     got {execution_arn:?}"
                )
            });
        assert!(
            is_execution_id(suffix),
            "case {case:?}: expected an execution id, got {suffix:?}"
        );
        assert_eq!(
            member(&started, "recoveryPlanArn"),
            plan_arn,
            "case {case:?}: the execution reports the plan it executes, got {started}"
        );
        assert_eq!(
            member(&started, "mode"),
            *mode,
            "case {case:?}: the execution reports the mode asked for, got {started}"
        );
        assert_eq!(
            member(&started, "status"),
            STATUS_CREATED,
            "case {case:?}: a start reports the status it accepted the execution in, \
             got {started}"
        );
        assert!(
            RECOVERY_PLAN_EXECUTION_STATUS_VALUES.contains(&member(&started, "status").as_str()),
            "case {case:?}: the status is one of the model's own values, got {started}"
        );
        assert!(
            is_iso8601(&member(&started, "startedAt")),
            "case {case:?}: startedAt is an ISO-8601 instant, got {started}"
        );
        // `completedAt` and `errorDetail` belong to a finished execution, and this one
        // has only just started.
        for absent in ["completedAt", "errorDetail"] {
            assert!(
                started.get(absent).is_none_or(Value::is_null),
                "case {case:?}: {absent} is not reported for an execution that is \
                 still running, got {started}"
            );
        }
        let wanted_tags = extra
            .iter()
            .find(|(name, _)| *name == "tags")
            .map_or_else(|| json!({}), |(_, value)| value.clone());
        assert_eq!(
            started.get("tags").cloned().unwrap_or_else(|| json!({})),
            wanted_tags,
            "case {case:?}: the execution carries the tag set the start named, \
             got {started}"
        );

        // The read reports the SAME execution, twice over: only the clock-owed status
        // may differ, and nothing a read does may change what the next one sees.
        for look in 1..=2 {
            let read = get_execution(&router, region, &execution_arn).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}, read {look}: expected 200, got {read:?}"
            );
            let got = execution_of(&read).clone();
            for name in [
                "recoveryPlanExecutionArn",
                "recoveryPlanArn",
                "mode",
                "startedAt",
            ] {
                assert_eq!(
                    member(&got, name),
                    member(&started, name),
                    "case {case:?}, read {look}: {name} read back unchanged, got {got}"
                );
            }
            assert_eq!(
                got.get("tags").cloned().unwrap_or_else(|| json!({})),
                wanted_tags,
                "case {case:?}, read {look}: the tag set read back unchanged, got {got}"
            );
            let status = member(&got, "status");
            assert!(
                status == STATUS_CREATED || status == STATUS_FAILED,
                "case {case:?}, read {look}: an execution is in the status it was \
                 accepted in or in the one the clock owes it, got {status:?}"
            );
        }

        assert_eq!(
            stored_executions(&engine),
            index + 1,
            "case {case:?}: the start stored exactly one execution"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2 — a plan whose steps recover nothing has no execution to start
// ---------------------------------------------------------------------------

/// A start on a plan that recovers nothing is refused with the modelled
/// `ValidationException`, names the plan it was asked for, and stores nothing — and the
/// same plan, once it holds a `SERVER` step, is served. The rows differ along the
/// composition that makes a plan recover nothing: no step at all, and a step that is a
/// timed pause.
#[tokio::test]
async fn a_plan_that_recovers_nothing_cannot_be_executed() {
    let (router, engine) = drs_with_engine();

    let stepless = create_plan(&router, REGION, "Stepless plan").await;
    let wait_only = plan_holding_only_a_wait_step(&router, &engine, "Pause only plan").await;

    // The whole text each refusal carries, spelled out here rather than read off the
    // constructor the handler calls, so a change of wording fails this test instead of
    // moving with it. The one variable part is the plan's own `recoveryPlanID`.
    let stepless_message = format!(
        "Recovery plan '{}' has no steps. Add at least one step to the plan before \
         starting an execution.",
        plan_id_of(&stepless)
    );
    let wait_only_message = format!(
        "Recovery plan '{}' has no SERVER type steps and cannot be executed.",
        plan_id_of(&wait_only)
    );
    assert_eq!(
        (
            no_steps_message(plan_id_of(&stepless)),
            no_server_steps_message(plan_id_of(&wait_only)),
        ),
        (stepless_message.clone(), wait_only_message.clone()),
        "the service builds each refusal from one place, and this suite pins its text"
    );

    let rows = [
        (
            "a plan holding no step at all",
            stepless.clone(),
            stepless_message,
        ),
        (
            "a plan whose only step is a timed pause",
            wait_only.clone(),
            wait_only_message,
        ),
    ];

    for (case, plan_arn, expected) in &rows {
        for mode in ["DRILL", "RECOVERY"] {
            let answer = start_plan(&router, REGION, plan_arn, mode, &[]).await;
            assert_eq!(
                answer.status, 400,
                "case {case:?} in {mode}: expected 400, got {answer:?}"
            );
            assert_eq!(
                answer.error_code.as_deref(),
                Some("ValidationException"),
                "case {case:?} in {mode}: expected a ValidationException, got {answer:?}"
            );
            assert_eq!(
                &message_of(&answer),
                expected,
                "case {case:?} in {mode}: expected the refusal to name the plan, \
                 got {answer:?}"
            );
            assert_eq!(
                stored_executions(&engine),
                0,
                "case {case:?} in {mode}: a refused start stores nothing"
            );
        }
    }

    // The control: the same plan, once a step of it recovers a source server, is
    // executed.
    add_server_step(&router, &engine, REGION, &stepless).await;
    let answer = start_plan(&router, REGION, &stepless, "DRILL", &[]).await;
    assert_eq!(
        answer.status, 201,
        "a plan whose step recovers a source server is executed, got {answer:?}"
    );
    assert_eq!(
        stored_executions(&engine),
        1,
        "the served start stored exactly one execution"
    );
}

/// The `recoveryPlanID` a plan's ARN addresses: what follows the resource type in a
/// Recovery Plan's ARN (`recovery-plan/<recoveryPlanID>`, the `RecoveryPlanResource` ARN
/// template).
fn plan_id_of(plan_arn: &str) -> &str {
    plan_arn
        .split_once(":recovery-plan/")
        .unwrap_or_else(|| panic!("expected a recovery-plan ARN, got {plan_arn:?}"))
        .1
}

// ---------------------------------------------------------------------------
// Rule 3 — an ARN nothing answers to is not found
// ---------------------------------------------------------------------------

/// A start whose `recoveryPlanArn` addresses no plan of this account is 404
/// `ResourceNotFoundException` naming the plan the ARN addresses, and stores nothing.
/// The rows differ along WHY the ARN addresses nothing: never minted, a stored plan's id
/// under another Region, account or resource type, and a plan that has been deleted.
#[tokio::test]
async fn an_arn_no_plan_answers_to_is_not_found() {
    let (router, engine) = drs_with_engine();

    // A plan that is executable, then deleted: its ARN addressed a live plan a moment
    // ago, and addresses nothing now.
    let deleted = create_plan(&router, REGION, "Deleted plan").await;
    add_server_step(&router, &engine, REGION, &deleted).await;
    let answer = call_in(
        &router,
        REGION,
        "DeleteRecoveryPlan",
        &json!({"recoveryPlanArn": deleted}),
    )
    .await;
    assert!(
        (200..300).contains(&answer.status),
        "deleting {deleted}: expected a success, got {answer:?}"
    );

    // A live plan, so the rows below differ from it only in the ARN they name.
    let live = create_plan(&router, REGION, "Live plan").await;
    let live_id = plan_id_of(&live).to_string();

    let rows = [
        (
            "a plan id this account never minted",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan/plan-00000000000000000"),
        ),
        (
            "a stored plan's id under another Region",
            format!("arn:aws:drs:us-east-2:{ACCOUNT}:recovery-plan/{live_id}"),
        ),
        (
            "a stored plan's id under another account",
            format!("arn:aws:drs:{REGION}:210987654321:recovery-plan/{live_id}"),
        ),
        (
            "a stored plan's id under another resource type",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan-x/{live_id}"),
        ),
        ("a plan that has been deleted", deleted.clone()),
    ];

    for (case, plan_arn) in &rows {
        let answer = start_plan(&router, REGION, plan_arn, "DRILL", &[]).await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected 404, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected a ResourceNotFoundException, got {answer:?}"
        );
        assert_eq!(
            message_of(&answer),
            not_found_message(plan_arn),
            "case {case:?}: expected the refusal to name the plan, got {answer:?}"
        );
        assert_eq!(
            stored_executions(&engine),
            0,
            "case {case:?}: a refused start stores nothing"
        );
    }

    // The same rule on the read side: an execution ARN this account holds no execution
    // for is not found. A value that is not an execution ARN at all is refused on the
    // VALUE instead, which `recovery_plan_execution_arn_refusals` is about.
    add_server_step(&router, &engine, REGION, &live).await;
    let started = start_plan(&router, REGION, &live, "DRILL", &[]).await;
    assert_eq!(
        started.status, 201,
        "the live plan is executed, got {started:?}"
    );
    let execution_arn = execution_arn_of(&started);

    let unknown = [
        (
            "an execution id no start minted",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:{ARN_RESOURCE_PREFIX}exec-00000000000000000"),
        ),
        (
            "a stored execution's id under another Region",
            format!(
                "arn:aws:drs:us-east-1:{ACCOUNT}:{ARN_RESOURCE_PREFIX}{}",
                execution_arn
                    .rsplit_once('/')
                    .expect("the execution's ARN carries its id")
                    .1
            ),
        ),
    ];
    for (case, arn) in &unknown {
        let answer = get_execution(&router, REGION, arn).await;
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected 404, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected a ResourceNotFoundException, got {answer:?}"
        );
    }

    // And the execution that WAS started is still readable after every refusal above.
    let read = get_execution(&router, REGION, &execution_arn).await;
    assert_eq!(
        read.status, 200,
        "the started execution survives the refusals, got {read:?}"
    );
}

// ---------------------------------------------------------------------------
// Rules 4 and 5 — one request is one execution, one plan is one execution at a time
// ---------------------------------------------------------------------------

/// One row of the token-reuse table: the start that carries a token an earlier start
/// already used, and what it asks for instead.
struct Reused {
    case: &'static str,
    plan_arn: String,
    mode: &'static str,
    /// Members merged over `recoveryPlanArn` and `mode` in the request body.
    extra: Vec<(&'static str, Value)>,
}

/// A start repeating a `clientToken` for the same request reports the execution that
/// token already began; a start reusing that token for a different request is refused;
/// a start on the same plan while that execution is running is refused; another plan's
/// start is served; and once the running execution has settled the plan takes a new one.
#[tokio::test]
async fn a_repeated_token_reports_one_execution_and_a_plan_runs_one_at_a_time() {
    let (router, engine) = drs_with_engine();

    let plan = create_plan(&router, REGION, "Tokened plan").await;
    for index in [8, 9] {
        register_source_server(&engine, REGION, index);
    }
    add_server_step(&router, &engine, REGION, &plan).await;

    // The request this token names: a plan, a mode, one source server and a tag set.
    let asked: Vec<(&str, Value)> = vec![
        ("clientToken", json!("token-one")),
        ("tags", json!({"env": "test"})),
        ("sourceServers", json!([execution_source_server(9)])),
    ];
    let first = start_plan(&router, REGION, &plan, "DRILL", &asked).await;
    assert_eq!(first.status, 201, "the first start: got {first:?}");
    let execution_arn = execution_arn_of(&first);
    // The execution stays running for the refusals below: the store holds the instant
    // its terminal status falls due, so the case drives that instant instead of racing
    // the span (which `the_terminal_status_is_owed_by_the_clock` exercises unmoved).
    settle_in(&engine, &execution_arn, Duration::from_secs(3_600));

    // Rule 4, served: the same request again is the same execution, however often it is
    // repeated and whichever Region it is signed for.
    for look in 1..=2 {
        let again = start_plan(&router, REGION, &plan, "DRILL", &asked).await;
        assert_eq!(
            again.status, 201,
            "repeat {look}: a repeat of one start is served, got {again:?}"
        );
        assert_eq!(
            execution_arn_of(&again),
            execution_arn,
            "repeat {look}: a repeated token reports the execution it already began, \
             got {again:?}"
        );
        assert_eq!(
            stored_executions(&engine),
            1,
            "repeat {look}: a repeat begins no second execution"
        );
    }

    // Rule 4, refused: the same token carried by a start that asks for something else.
    // The rows differ along WHICH part of the request the token was reused for.
    let other_plan = create_plan(&router, REGION, "Other plan").await;
    add_server_step(&router, &engine, REGION, &other_plan).await;
    let reused = [
        Reused {
            case: "the token of another plan's start",
            plan_arn: other_plan.clone(),
            mode: "DRILL",
            extra: asked.clone(),
        },
        Reused {
            case: "the token with another mode",
            plan_arn: plan.clone(),
            mode: "RECOVERY",
            extra: asked.clone(),
        },
        Reused {
            case: "the token with another source server",
            plan_arn: plan.clone(),
            mode: "DRILL",
            extra: vec![
                ("clientToken", json!("token-one")),
                ("tags", json!({"env": "test"})),
                ("sourceServers", json!([execution_source_server(8)])),
            ],
        },
        Reused {
            case: "the token with another tag set",
            plan_arn: plan.clone(),
            mode: "DRILL",
            extra: vec![
                ("clientToken", json!("token-one")),
                ("tags", json!({"env": "prod"})),
                ("sourceServers", json!([execution_source_server(9)])),
            ],
        },
    ];
    for Reused {
        case,
        plan_arn: target,
        mode,
        extra,
    } in &reused
    {
        let answer = start_plan(&router, REGION, target, mode, extra).await;
        assert_eq!(
            answer.status, 409,
            "case {case:?}: expected 409, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ConflictException"),
            "case {case:?}: expected a ConflictException, got {answer:?}"
        );
        assert!(
            message_of(&answer).contains("token-one"),
            "case {case:?}: expected the refusal to name the token, got {answer:?}"
        );
        assert_eq!(
            stored_executions(&engine),
            1,
            "case {case:?}: a refused start begins no execution"
        );
    }

    // Rule 5: a different request on the SAME plan conflicts with the execution that is
    // still running.
    let conflicting: [(&str, Vec<(&str, Value)>); 2] = [
        ("another token", vec![("clientToken", json!("token-two"))]),
        ("no token at all", vec![]),
    ];
    for (case, extra) in &conflicting {
        let answer = start_plan(&router, REGION, &plan, "DRILL", extra).await;
        assert_eq!(
            answer.status, 409,
            "case {case:?}: expected 409, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ConflictException"),
            "case {case:?}: expected a ConflictException, got {answer:?}"
        );
        assert_eq!(
            stored_executions(&engine),
            1,
            "case {case:?}: a refused start begins no execution"
        );
    }

    // Another plan is another execution: the bound is per plan, not per account.
    let served = start_plan(
        &router,
        REGION,
        &other_plan,
        "RECOVERY",
        &[("clientToken", json!("token-three"))],
    )
    .await;
    assert_eq!(
        served.status, 201,
        "another plan's start is served, got {served:?}"
    );
    assert_ne!(
        execution_arn_of(&served),
        execution_arn,
        "another plan's start is its own execution, got {served:?}"
    );
    assert_eq!(
        stored_executions(&engine),
        2,
        "two plans hold one execution each"
    );

    // And the bound holds nothing back once the running execution has reached its
    // terminal status: the plan takes a new execution, and the settled one stays.
    settle_now(&engine, &execution_arn);
    let next = start_plan(
        &router,
        REGION,
        &plan,
        "DRILL",
        &[("clientToken", json!("token-four"))],
    )
    .await;
    assert_eq!(
        next.status, 201,
        "a plan whose execution has settled takes a new one, got {next:?}"
    );
    assert_ne!(
        execution_arn_of(&next),
        execution_arn,
        "the new start is its own execution, got {next:?}"
    );
    let settled = get_execution(&router, REGION, &execution_arn).await;
    assert!(
        is_terminal(&member(execution_of(&settled), "status")),
        "the execution that settled keeps its terminal status, got {settled:?}"
    );
    assert_eq!(
        stored_executions(&engine),
        3,
        "every execution started is still held"
    );
}

// ---------------------------------------------------------------------------
// Rule 6 — the terminal status is owed by the clock
// ---------------------------------------------------------------------------

/// An execution is accepted in the status the start reports and reaches its terminal
/// status a fixed span later, carrying the members of a finished execution. The
/// transition arrives from the CLOCK: the test waits for the CONDITION, and the reads it
/// performs on the way neither bring the transition forward nor change anything else
/// about the execution.
#[tokio::test]
async fn the_terminal_status_is_owed_by_the_clock() {
    assert!(
        !SETTLES_AFTER.is_zero(),
        "the span before an execution settles is never zero, so a caller acting \
         straight after the start still sees the status the start reported, got \
         {SETTLES_AFTER:?}"
    );

    let (router, engine) = drs_with_engine();
    let plan = create_plan(&router, REGION, "Polled plan").await;
    add_server_step(&router, &engine, REGION, &plan).await;

    let started = start_plan(&router, REGION, &plan, "RECOVERY", &[]).await;
    assert_eq!(started.status, 201, "the start: got {started:?}");
    let before = execution_of(&started).clone();
    let execution_arn = member(&before, "recoveryPlanExecutionArn");
    assert_eq!(
        member(&before, "status"),
        STATUS_CREATED,
        "a start reports the status it accepted the execution in, got {before}"
    );

    let after = poll_until_status(&router, &execution_arn, STATUS_FAILED).await;
    let settled = execution_of(&after).clone();
    for name in [
        "recoveryPlanExecutionArn",
        "recoveryPlanArn",
        "mode",
        "startedAt",
    ] {
        assert_eq!(
            member(&settled, name),
            member(&before, name),
            "the transition changed only what finishing an execution changes: {name} \
             moved, got {settled}"
        );
    }
    // A finished execution reports when it finished, and why there is nothing it
    // recovered.
    assert!(
        is_iso8601(&member(&settled, "completedAt")),
        "a finished execution reports completedAt as an ISO-8601 instant, got {settled}"
    );
    // The whole detail, spelled out here rather than read off the constructor the
    // handler calls, so a change of wording fails this test instead of moving with it.
    let expected_detail = json!({
        "code": "StepExecutionNotPerformed",
        "message": "No step of this Recovery Plan was executed: this emulator does not \
                    launch recovery instances, so no source server was recovered.",
    });
    let detail = not_performed();
    assert_eq!(
        json!({"code": detail.code, "message": detail.message}),
        expected_detail,
        "the service builds that detail from one place, and this suite pins its text"
    );
    assert_eq!(
        settled.get("errorDetail").cloned().unwrap_or(Value::Null),
        expected_detail,
        "a finished execution reports what was not carried out, got {settled}"
    );

    // The reads neither began another execution nor moved the one that settled: the
    // plan still holds exactly one, reported the same way however often it is read.
    assert_eq!(
        stored_executions(&engine),
        1,
        "polling an execution begins no other"
    );
    let again = get_execution(&router, REGION, &execution_arn).await;
    assert_eq!(again.status, 200, "the execution is still readable");
    assert_eq!(
        execution_of(&again),
        &settled,
        "a status the clock already owed stays reported, got {again:?}"
    );
}
