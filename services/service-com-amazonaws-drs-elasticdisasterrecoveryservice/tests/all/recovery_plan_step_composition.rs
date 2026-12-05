// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for composing a DRS Recovery Plan out of steps: what a step
//! creation persists, where the step lands in the plan's order, which compositions the
//! service refuses, and what the plan's steps read back as.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is
//! asserted is the wire behaviour (status, error code, JSON body), not a handler's
//! Rust return value. The harness (the router, `call_in`, `Answer`) is the one
//! `replication_configuration_template_lifecycle` builds.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! 1. A step creation mints the step's id and ARN under the ARN of the plan that holds
//!    it, persists the name and configuration the request supplied, stamps both
//!    timestamps with the instant of the call, places the step at the 1-based position
//!    `stepOrder` names (after the last step the plan holds, for a request that names
//!    none), and reports the STORED step — which is the step `ListRecoveryPlanSteps`
//!    reports for that plan, at that position.
//! 2. Every step a plan holds reports its own 1-based position, so the orders of a
//!    plan's steps are contiguous and distinct however the steps were inserted.
//! 3. A WAIT step is a timed pause between steps, so it cannot be the first step of a
//!    plan: a creation that would place one first is refused with HTTP 400
//!    `ValidationException` and a fixed message, stores nothing, and leaves the plan and
//!    its steps exactly as they were. The same WAIT step anywhere else is served.
//! 4. `clientToken` is modelled `@idempotencyToken`: a creation repeating a token
//!    reports the step that token already minted instead of adding a second one, while
//!    creations carrying different tokens, or none, each add their own. A token names
//!    ONE request, so a creation carrying one already spent on a request with other
//!    parameters is 409 `ConflictException` and adds nothing.
//! 5. A plan holds at most the bound `stepOrder`'s modelled range states; the creation
//!    past it is the modelled `ServiceQuotaExceededException` (402) and stores nothing.
//! 6. An ARN this account holds no plan for is 404 `ResourceNotFoundException` — for the
//!    creation and for the listing alike — and changes nothing.
//! 7. The listing walks every step of a plan exactly once, in step order, whatever page
//!    size the caller asks for, and changes nothing a later caller sees.
//!
//! A SERVER step recovers the source servers it names, so every row here composes its
//! steps out of source servers the account HOLDS (see [`composed`]); the rule about a
//! step naming servers it does not hold is
//! `crate::recovery_plan_step_server_resolution`.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::recovery_plan_steps::STEPS_PER_PLAN;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::ComAmazonawsDrsElasticdisasterrecoveryserviceState as DrsState;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::SourceServerRecord;
use smithy_server_runtime::MultiServiceRouter;

use crate::recovery_plan_create_conflicts::TOKEN_REUSED_MESSAGE;
use crate::recovery_plan_lifecycle::{
    arn_of, is_iso8601, not_found_message, plan_of, stored_plans, text,
};
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine, Answer};

/// The Region every request in this suite signs for, except the rows that pin an ARN's
/// Region segment.
const REGION: &str = "eu-west-1";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`),
/// which every ARN it reports carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The whole message AWS refuses a WAIT step in the first position of a recovery plan
/// with: fixed text for that error class, naming nothing of the request.
const WAIT_CANNOT_BE_FIRST_MESSAGE: &str = "A WAIT step cannot be the first step in a recovery plan.";

/// How many source servers the store of a row holds: every index the `server_config`
/// rows of this suite name.
const SERVERS_HELD: usize = 10;

/// The router of this suite, over a store already holding the source servers its SERVER
/// steps recover.
///
/// A source server is registered by the replication agent, which this emulator does not
/// model, so the one way to hold one is to write the store directly — and a SERVER step
/// names the servers it recovers by their ARNs, so the servers a row names have to be
/// servers the account holds.
fn composed() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = drs_with_engine();
    {
        let state = engine.state::<DrsState>();
        let mut store = state.lock();
        for index in 0..SERVERS_HELD {
            let arn = source_server_arn(index);
            let id = format!("s-{index:0>17}");
            store.source_servers.insert(
                id.clone(),
                SourceServerRecord {
                    source_server_id: id,
                    arn,
                    ..SourceServerRecord::default()
                },
            );
        }
    }
    (router, engine)
}

/// Create a plan and answer the ARN it minted.
async fn create_plan(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call_in(router, REGION, "CreateRecoveryPlan", &json!({"name": name})).await;
    assert_eq!(
        answer.status, 201,
        "create plan {name:?}: expected 201, got {answer:?}"
    );
    arn_of(&answer)
}

/// `CreateRecoveryPlanStep` with `body`.
async fn create_step(router: &MultiServiceRouter, body: &Value) -> Answer {
    call_in(router, REGION, "CreateRecoveryPlanStep", body).await
}

/// `ListRecoveryPlanSteps` for one plan, at the page size the caller names.
async fn list_steps(
    router: &MultiServiceRouter,
    plan_arn: &str,
    max_results: Option<i64>,
    next_token: Option<&str>,
) -> Answer {
    let mut body = json!({"recoveryPlanArn": plan_arn});
    if let Some(max_results) = max_results {
        body["maxResults"] = json!(max_results);
    }
    if let Some(token) = next_token {
        body["nextToken"] = json!(token);
    }
    call_in(router, REGION, "ListRecoveryPlanSteps", &body).await
}

/// The steps one listing reported, failing the test on anything but the modelled 200.
async fn steps_of(router: &MultiServiceRouter, case: &str, plan_arn: &str) -> Vec<Value> {
    let answer = list_steps(router, plan_arn, None, None).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected the steps to list, got {answer:?}"
    );
    answer
        .member("recoveryPlanSteps")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case}: expected recoveryPlanSteps, got {answer:?}"))
        .clone()
}

/// The `recoveryPlanStep` structure a creation reported.
fn step_of(answer: &Answer) -> &Value {
    answer
        .member("recoveryPlanStep")
        .unwrap_or_else(|| panic!("expected a recoveryPlanStep member, got {answer:?}"))
}

/// A string member of a reported step.
fn member(step: &Value, name: &str) -> String {
    step.get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `stepOrder` of a reported step.
fn order_of(step: &Value) -> i64 {
    step.get("stepOrder")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("expected a stepOrder, got {step}"))
}

/// A `SourceServerARN` of this account: the model's pattern is
/// `^arn:(?:[0-9a-zA-Z_-]+:){3}([0-9]{12,}):source-server/(s-[0-9a-zA-Z]{17})$`, so the
/// id is `s-` and exactly 17 alphanumerics.
fn source_server_arn(index: usize) -> String {
    format!("arn:aws:drs:{REGION}:{ACCOUNT}:source-server/s-{index:0>17}")
}

/// A SERVER-type `configuration` recovering `servers` source servers in parallel —
/// `ServerStepConfiguration$servers` is `@length(min: 1, max: 100)`.
fn server_config(servers: usize) -> Value {
    let servers: Vec<Value> = (0..servers)
        .map(|index| json!({"serverArn": source_server_arn(index)}))
        .collect();
    json!({"serverStepConfiguration": {"servers": servers}})
}

/// A WAIT-type `configuration` pausing for `minutes` — `WaitStepConfiguration$waitDurationMinutes`
/// is `@range(min: 1, max: 120)`.
fn wait_config(minutes: i64) -> Value {
    json!({"waitStepConfiguration": {"waitDurationMinutes": minutes}})
}

/// Whether `value` is a step id as this service mints one: the `step-` prefix and the
/// 17-character base-62 suffix every id of this service carries.
fn is_step_id(value: &str) -> bool {
    let Some(suffix) = value.strip_prefix("step-") else {
        return false;
    };
    suffix.len() == 17 && suffix.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Add a SERVER step to `plan_arn` so a WAIT step has something to pause after, and
/// answer the step's ARN.
async fn anchor_step(router: &MultiServiceRouter, plan_arn: &str, name: &str) -> String {
    let answer = create_step(
        router,
        &json!({
            "recoveryPlanArn": plan_arn,
            "stepName": name,
            "configuration": server_config(1),
        }),
    )
    .await;
    assert_eq!(
        answer.status, 201,
        "anchor step {name:?}: expected 201, got {answer:?}"
    );
    member(step_of(&answer), "recoveryPlanStepArn")
}

/// Every step a plan reports carries its own 1-based position: rule 2, checked after
/// every row that changes a plan.
fn assert_contiguous_orders(case: &str, steps: &[Value]) {
    let orders: Vec<i64> = steps.iter().map(order_of).collect();
    let expected: Vec<i64> = (1..=i64::try_from(steps.len()).unwrap_or_default()).collect();
    assert_eq!(
        orders, expected,
        "case {case}: a plan's step orders must be contiguous and 1-based, got {orders:?}"
    );
}

// ---------------------------------------------------------------------------
// Rules 1 and 2 — a created step is stored, placed and read back
// ---------------------------------------------------------------------------

/// Every creation reports a step built from the request, the plan and the clock; the
/// plan keeps it at the position the request asked for; and `ListRecoveryPlanSteps`
/// reports exactly that step there. Each row runs on its own plan that already holds one
/// SERVER step, so the rows differ along what the rule generalises over: the type of
/// configuration (SERVER with one server, SERVER with several and both impact levels,
/// WAIT at each end of its modelled duration), the form and length of the step name, and
/// the `stepOrder` asked for — absent, the position after the last step, the first
/// position, and an order past the end of the plan.
#[tokio::test]
async fn a_created_step_is_stored_at_the_order_asked_for_and_listed_back() {
    // `RecoveryPlanStepName` is length 1..256, pattern `^[a-zA-Z0-9][a-zA-Z0-9 _-]*$`;
    // `stepOrder` is `@range(min: 1, max: 20)`.
    let longest_name = "s".repeat(256);
    let cases: Vec<(&str, &str, Value, Option<i64>, i64)> = vec![
        (
            "a SERVER step with one server, no stepOrder",
            "Recover the web tier",
            server_config(1),
            None,
            2,
        ),
        (
            "a SERVER step with several servers and both impact levels",
            "Recover_the-db tier 2",
            json!({"serverStepConfiguration": {"servers": [
                {"serverArn": source_server_arn(7), "impactLevel": "CRITICAL"},
                {"serverArn": source_server_arn(8), "impactLevel": "OPTIONAL"},
                {"serverArn": source_server_arn(9)},
            ]}}),
            None,
            2,
        ),
        (
            "a WAIT step at the shortest modelled duration, no stepOrder",
            "Pause",
            wait_config(1),
            None,
            2,
        ),
        (
            "a WAIT step at the longest modelled duration, placed after the first step",
            "0 pause for two hours",
            wait_config(120),
            Some(2),
            2,
        ),
        (
            "a SERVER step placed FIRST, displacing the step already held",
            "Recover the network",
            server_config(2),
            Some(1),
            1,
        ),
        (
            "a WAIT step whose stepOrder is past the end of the plan",
            "Trailing pause",
            wait_config(30),
            Some(20),
            2,
        ),
        (
            "a one-character step name",
            "A",
            server_config(1),
            Some(2),
            2,
        ),
        (
            "a step name at the greatest modelled length",
            longest_name.as_str(),
            server_config(1),
            None,
            2,
        ),
    ];

    let (router, engine) = composed();
    for (index, (case, step_name, configuration, step_order, expected_order)) in
        cases.iter().enumerate()
    {
        // A plan's name is a key within its Region (see
        // `crate::recovery_plan_create_conflicts`), so each row composes a plan of its
        // own name; what the rows vary is the STEP.
        let plan_name = format!("Composed {index}");
        let plan_arn = create_plan(&router, &plan_name).await;
        let anchor = anchor_step(&router, &plan_arn, "Recover the first tier").await;

        let mut body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": step_name,
            "configuration": configuration,
        });
        if let Some(order) = step_order {
            body["stepOrder"] = json!(order);
        }
        let answer = create_step(&router, &body).await;
        assert_eq!(
            answer.status, 201,
            "case {case}: expected 201 for {body}, got {answer:?}"
        );
        let step = step_of(&answer).clone();

        // The id the service minted, and the ARN built from it: a step hangs off the
        // plan that holds it, so its ARN extends the plan's.
        let step_arn = member(&step, "recoveryPlanStepArn");
        let step_id = step_arn
            .rsplit_once("/step/")
            .map(|(_, id)| id.to_string())
            .unwrap_or_else(|| panic!("case {case}: expected a step ARN, got {step_arn:?}"));
        assert!(
            is_step_id(&step_id),
            "case {case}: expected a minted step id, got {step_id:?} in {step_arn:?}"
        );
        assert_eq!(
            step_arn,
            format!("{plan_arn}/step/{step_id}"),
            "case {case}: a step's ARN must extend its plan's"
        );
        assert_ne!(
            step_arn, anchor,
            "case {case}: every creation mints its own step"
        );

        // Every other member comes from the request, from the plan's order, or from
        // the clock.
        assert_eq!(
            step.get("stepName"),
            body.get("stepName"),
            "case {case}: the name must be the one created, got {step}"
        );
        assert_eq!(
            step.get("configuration"),
            body.get("configuration"),
            "case {case}: the configuration must be the one created, got {step}"
        );
        assert_eq!(
            order_of(&step),
            *expected_order,
            "case {case}: wrong position for stepOrder {step_order:?}, got {step}"
        );
        let created_at = member(&step, "createdAt");
        let updated_at = member(&step, "updatedAt");
        assert!(
            is_iso8601(&created_at) && is_iso8601(&updated_at),
            "case {case}: both timestamps must be ISO-8601 in UTC, got {step}"
        );
        assert_eq!(
            created_at, updated_at,
            "case {case}: a step nothing has changed was last updated when it was \
             created, got {step}"
        );

        // The listing reports the STORED step, at the position it was placed at, and a
        // second listing reports the same steps: the read changes nothing.
        let listed = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            listed.len(),
            2,
            "case {case}: the plan must hold the anchor and this step, got {listed:?}"
        );
        assert_contiguous_orders(case, &listed);
        let index = usize::try_from(*expected_order - 1).expect("a 1-based order");
        assert_eq!(
            listed[index], step,
            "case {case}: the listing must report the created step at its order, got \
             {listed:?}"
        );
        let again = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            again, listed,
            "case {case}: a second listing must report the same steps, got {again:?}"
        );

        // The plan the steps belong to is still the plan that was created, and its
        // `updatedAt` is never earlier than its `createdAt`.
        let read = call_in(
            &router,
            REGION,
            "GetRecoveryPlan",
            &json!({"recoveryPlanArn": plan_arn}),
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case}: the plan must still read back, got {read:?}"
        );
        let plan = plan_of(&read);
        assert_eq!(
            member(plan, "name"),
            plan_name,
            "case {case}: a step creation must not change the plan's name, got {plan}"
        );
        assert!(
            member(plan, "updatedAt") >= member(plan, "createdAt"),
            "case {case}: a plan's updatedAt must not precede its createdAt, got {plan}"
        );
    }

    assert_eq!(
        stored_plans(&engine),
        cases.len(),
        "each row composes its own plan"
    );
}

// ---------------------------------------------------------------------------
// Rule 3 — a WAIT step cannot be the plan's first step
// ---------------------------------------------------------------------------

/// A creation that would put a WAIT step in the first position of a plan is refused with
/// HTTP 400 `ValidationException` and the service's fixed message for that refusal, and
/// stores nothing: the plan's steps are the steps it held before, and the plan itself
/// still reads back with its own name. The rows differ along how the request reaches the
/// first position — an explicit first order, no order at all on an empty plan, an order
/// past the end of an empty plan, and an explicit first order on a plan that already
/// holds steps — and along the WAIT durations the model allows.
#[tokio::test]
async fn a_wait_step_in_the_first_position_is_refused_and_stores_nothing() {
    // (case, how many SERVER steps the plan holds first, the stepOrder asked for, the
    // WAIT duration)
    let refused: Vec<(&str, usize, Option<i64>, i64)> = vec![
        ("an empty plan, stepOrder 1", 0, Some(1), 5),
        ("an empty plan, no stepOrder at all", 0, None, 1),
        ("an empty plan, stepOrder 2 — past its end", 0, Some(2), 60),
        (
            "an empty plan, stepOrder 20 — the greatest the model allows",
            0,
            Some(20),
            120,
        ),
        ("a plan holding one step, stepOrder 1", 1, Some(1), 5),
        ("a plan holding three steps, stepOrder 1", 3, Some(1), 15),
    ];

    let (router, _engine) = composed();
    for (index, (case, held, step_order, minutes)) in refused.iter().enumerate() {
        let plan_name = format!("Ordered {index}");
        let plan_arn = create_plan(&router, &plan_name).await;
        for index in 0..*held {
            anchor_step(&router, &plan_arn, &format!("Recover tier {index}")).await;
        }
        let before = steps_of(&router, case, &plan_arn).await;

        let mut body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "sim pause",
            "configuration": wait_config(*minutes),
        });
        if let Some(order) = step_order {
            body["stepOrder"] = json!(order);
        }
        let answer = create_step(&router, &body).await;
        assert_eq!(
            answer.status, 400,
            "case {case}: expected 400 for {body}, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ValidationException"),
            "case {case}: expected ValidationException, got {answer:?}"
        );
        assert_eq!(
            text(&answer, "message"),
            WAIT_CANNOT_BE_FIRST_MESSAGE,
            "case {case}: wrong message in {answer:?}"
        );
        assert_eq!(
            text(&answer, "reason"),
            "FIELD_VALIDATION_FAILED",
            "case {case}: wrong reason in {answer:?}"
        );

        // Nothing was created: the plan holds the steps it held, and the plan itself is
        // untouched.
        let after = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            after, before,
            "case {case}: a refused creation must store nothing, got {after:?}"
        );
        assert_eq!(
            after.len(),
            *held,
            "case {case}: the plan must hold exactly the steps it held, got {after:?}"
        );
        let read = call_in(
            &router,
            REGION,
            "GetRecoveryPlan",
            &json!({"recoveryPlanArn": plan_arn}),
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case}: the plan must survive the refusal, got {read:?}"
        );
        assert_eq!(
            member(plan_of(&read), "name"),
            plan_name,
            "case {case}: the plan must still report its own name, got {read:?}"
        );
    }
}

/// The same WAIT step anywhere but the first position is served: the rule refuses a
/// POSITION, not a configuration. The rows place a WAIT step after the steps a plan
/// holds, between two of them, and at the end by naming no order at all.
#[tokio::test]
async fn a_wait_step_after_another_step_is_served() {
    // (case, how many SERVER steps the plan holds first, the stepOrder asked for, the
    // position the WAIT step must take)
    let served: Vec<(&str, usize, Option<i64>, i64)> = vec![
        ("one step held, stepOrder 2", 1, Some(2), 2),
        ("one step held, no stepOrder", 1, None, 2),
        ("three steps held, stepOrder 2", 3, Some(2), 2),
        ("three steps held, stepOrder 3", 3, Some(3), 3),
        ("three steps held, no stepOrder", 3, None, 4),
    ];

    let (router, _engine) = composed();
    for (index, (case, held, step_order, expected_order)) in served.iter().enumerate() {
        let plan_arn = create_plan(&router, &format!("Paused {index}")).await;
        for index in 0..*held {
            anchor_step(&router, &plan_arn, &format!("Recover tier {index}")).await;
        }

        let mut body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "sim pause",
            "configuration": wait_config(10),
        });
        if let Some(order) = step_order {
            body["stepOrder"] = json!(order);
        }
        let answer = create_step(&router, &body).await;
        assert_eq!(
            answer.status, 201,
            "case {case}: a WAIT step that is not first is served, got {answer:?}"
        );
        let step = step_of(&answer).clone();
        assert_eq!(
            order_of(&step),
            *expected_order,
            "case {case}: wrong position for stepOrder {step_order:?}, got {step}"
        );

        let listed = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            listed.len(),
            held + 1,
            "case {case}: the plan must hold the WAIT step too, got {listed:?}"
        );
        assert_contiguous_orders(case, &listed);
        let index = usize::try_from(*expected_order - 1).expect("a 1-based order");
        assert_eq!(
            listed[index], step,
            "case {case}: the WAIT step must be listed at its order, got {listed:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 4 — the idempotency token identifies the creation
// ---------------------------------------------------------------------------

/// A creation carrying a `clientToken` an earlier creation on the same plan carried
/// reports that step again and adds nothing; one carrying a different token, or none,
/// adds its own step. The rows cross repeated tokens with the token forms the model
/// allows (`ClientIdempotencyToken`, length 0..64), including the empty token, which
/// names no request.
#[tokio::test]
async fn a_repeated_client_token_reports_the_step_it_already_added() {
    let longest_token = "t".repeat(64);
    let tokens: Vec<(&str, Value)> = vec![
        ("a plain token", json!("step-token-1")),
        (
            "a token of the greatest modelled length",
            json!(longest_token),
        ),
    ];

    let (router, _engine) = composed();
    let plan_arn = create_plan(&router, "Idempotent").await;
    let mut distinct: BTreeSet<String> = BTreeSet::new();
    distinct.insert(anchor_step(&router, &plan_arn, "Recover the first tier").await);

    for (case, token) in &tokens {
        let body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "sim pause",
            "configuration": wait_config(5),
            "clientToken": token,
        });
        let first = create_step(&router, &body).await;
        assert_eq!(
            first.status, 201,
            "case {case}: expected 201, got {first:?}"
        );
        let step = step_of(&first).clone();
        assert!(
            distinct.insert(member(&step, "recoveryPlanStepArn")),
            "case {case}: expected a step of its own, got {step} again"
        );

        // Twice more with the same token: the same step, member for member — so the
        // repeat reports what the token added rather than a second step.
        for attempt in 1..=2 {
            let repeat = create_step(&router, &body).await;
            assert_eq!(
                repeat.status, 201,
                "case {case}, repeat {attempt}: got {repeat:?}"
            );
            assert_eq!(
                step_of(&repeat),
                &step,
                "case {case}, repeat {attempt}: a repeated token must report the step \
                 it added, got {repeat:?}"
            );
        }
    }

    // Creations that name NO token are separate steps, and so is one under another
    // token. An empty token is within the member's length and names no request, so two
    // creations carrying it are two steps as well.
    let separate: Vec<(&str, Value)> = vec![
        ("no token, first", json!(null)),
        ("no token, second", json!(null)),
        ("an empty token, first", json!("")),
        ("an empty token, second", json!("")),
        ("another token", json!("step-token-2")),
    ];
    for (case, token) in &separate {
        let mut body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "sim pause",
            "configuration": wait_config(5),
        });
        if let Some(token) = token.as_str() {
            body["clientToken"] = json!(token);
        }
        let answer = create_step(&router, &body).await;
        assert_eq!(answer.status, 201, "case {case}: got {answer:?}");
        let arn = member(step_of(&answer), "recoveryPlanStepArn");
        assert!(
            distinct.insert(arn.clone()),
            "case {case}: expected a step of its own, got {arn:?} again"
        );
    }

    let listed = steps_of(&router, "every creation", &plan_arn).await;
    assert_eq!(
        listed.len(),
        distinct.len(),
        "a repeated token must add nothing: the plan holds one step per distinct \
         creation, {distinct:?}"
    );
    assert_contiguous_orders("every creation", &listed);
}

/// A creation carrying a `clientToken` already spent on a creation with OTHER
/// parameters is refused and adds nothing, while a repeat of the whole request that
/// token was spent on still reports the step it added. The rows differ along WHICH
/// parameter differs: the step name, the wait duration, the configuration's type, the
/// servers a SERVER step recovers, and the `stepOrder` asked for (named, absent, or
/// another position).
#[tokio::test]
async fn a_step_token_spent_on_other_parameters_is_refused_as_a_conflict() {
    // (case, the creation the token is spent on, the creation that reuses it)
    let cases: Vec<(&str, Value, Value)> = vec![
        (
            "another step name",
            json!({"stepName": "sim pause", "configuration": wait_config(5)}),
            json!({"stepName": "sim halt", "configuration": wait_config(5)}),
        ),
        (
            "another wait duration",
            json!({"stepName": "sim pause", "configuration": wait_config(5)}),
            json!({"stepName": "sim pause", "configuration": wait_config(10)}),
        ),
        (
            "another configuration type",
            json!({"stepName": "sim pause", "configuration": wait_config(5)}),
            json!({"stepName": "sim pause", "configuration": server_config(1)}),
        ),
        (
            "another server in a SERVER configuration",
            json!({"stepName": "recover tier", "configuration": server_config(1)}),
            json!({"stepName": "recover tier", "configuration": server_config(2)}),
        ),
        (
            "a stepOrder the first creation did not name",
            json!({"stepName": "sim pause", "configuration": wait_config(5)}),
            json!({"stepName": "sim pause", "configuration": wait_config(5), "stepOrder": 2}),
        ),
        (
            "another stepOrder",
            json!({"stepName": "sim pause", "configuration": wait_config(5), "stepOrder": 2}),
            json!({"stepName": "sim pause", "configuration": wait_config(5), "stepOrder": 3}),
        ),
    ];

    for (index, (case, spent_on, reuse)) in cases.iter().enumerate() {
        let (router, _engine) = composed();
        let plan_arn = create_plan(&router, &format!("Token spent {index}")).await;
        // The plan holds SERVER steps first, so no row's WAIT step would be the plan's
        // first step: what each row is about is the token, not the composition rule.
        for held in 0..3 {
            anchor_step(&router, &plan_arn, &format!("Recover tier {held}")).await;
        }

        let token = format!("step-reuse-{index}");
        let mut first_body = spent_on.clone();
        first_body["recoveryPlanArn"] = json!(plan_arn);
        first_body["clientToken"] = json!(token);
        let first = create_step(&router, &first_body).await;
        assert_eq!(
            first.status, 201,
            "case {case}: expected 201 for {first_body}, got {first:?}"
        );
        let added = step_of(&first).clone();
        let before = steps_of(&router, case, &plan_arn).await;

        let mut reuse_body = reuse.clone();
        reuse_body["recoveryPlanArn"] = json!(plan_arn);
        reuse_body["clientToken"] = json!(token);
        let refused = create_step(&router, &reuse_body).await;
        assert_eq!(
            refused.status, 409,
            "case {case}: expected 409 for {reuse_body}, got {refused:?}"
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some("ConflictException"),
            "case {case}: expected ConflictException, got {refused:?}"
        );
        assert_eq!(
            text(&refused, "message"),
            TOKEN_REUSED_MESSAGE,
            "case {case}: wrong message in {refused:?}"
        );

        // The refusal added nothing, and the token is not spent twice: a repeat of the
        // whole request it WAS spent on still reports the step it added.
        let after = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            after, before,
            "case {case}: a refused reuse must add nothing, got {after:?}"
        );
        let replay = create_step(&router, &first_body).await;
        assert_eq!(
            step_of(&replay),
            &added,
            "case {case}: a repeat of the request the token was spent on must report the \
             step it added, got {replay:?}"
        );
        assert_eq!(
            steps_of(&router, case, &plan_arn).await,
            before,
            "case {case}: the replay must add nothing, got {replay:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 5 — a plan holds at most the model's bound of steps
// ---------------------------------------------------------------------------

/// A plan accepts steps up to the bound `stepOrder`'s modelled range states and refuses
/// the next creation with the modelled `ServiceQuotaExceededException` (402), naming the
/// step resource type and this service — the refusal stores nothing and leaves every
/// step the plan holds listed.
#[tokio::test]
async fn a_plans_steps_are_bounded_by_the_modelled_order_range() {
    let (router, _engine) = composed();
    let plan_arn = create_plan(&router, "Full").await;
    for index in 0..STEPS_PER_PLAN {
        anchor_step(&router, &plan_arn, &format!("Recover tier {index}")).await;
    }
    let before = steps_of(&router, "at the bound", &plan_arn).await;
    assert_eq!(
        before.len(),
        STEPS_PER_PLAN,
        "the plan must hold the bound of steps before it is tested, got {before:?}"
    );
    assert_contiguous_orders("at the bound", &before);

    // One past the bound, both with and without an explicit order: the modelled quota
    // error, not a plan growing past the orders the model allows.
    for (case, step_order) in [("no stepOrder", None), ("stepOrder 20", Some(20))] {
        let mut body = json!({
            "recoveryPlanArn": plan_arn,
            "stepName": "One too many",
            "configuration": server_config(1),
        });
        if let Some(order) = step_order {
            body["stepOrder"] = json!(order);
        }
        let refused = create_step(&router, &body).await;
        assert_eq!(
            refused.status, 402,
            "case {case}: expected 402 past the bound, got {refused:?}"
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some("ServiceQuotaExceededException"),
            "case {case}: got {refused:?}"
        );
        assert_eq!(
            text(&refused, "resourceType"),
            "Recovery Plan Step",
            "case {case}: wrong resourceType in {refused:?}"
        );
        assert_eq!(
            text(&refused, "serviceCode"),
            "drs",
            "case {case}: wrong serviceCode in {refused:?}"
        );

        let after = steps_of(&router, case, &plan_arn).await;
        assert_eq!(
            after, before,
            "case {case}: a creation refused at the bound must store nothing"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 6 — an ARN no plan of this account answers to
// ---------------------------------------------------------------------------

/// Both step operations answer an ARN this store holds no plan for with 404
/// `ResourceNotFoundException`, reporting the service's name for the plan resource type,
/// the ARN the request named verbatim and the plan id that ARN addresses; neither changes
/// anything. The rows are ARNs absent for different reasons: ids nothing minted, and a
/// STORED plan's id addressed under another Region, another account or another resource
/// type.
#[tokio::test]
async fn an_arn_no_plan_answers_to_is_not_found_for_both_step_operations() {
    let (router, _engine) = composed();
    let present = create_plan(&router, "Present").await;
    anchor_step(&router, &present, "Recover the first tier").await;
    let id = present
        .split_once(":recovery-plan/")
        .map(|(_, id)| id.to_string())
        .expect("a recovery-plan ARN");

    let absent: Vec<(&str, String)> = vec![
        (
            "an id nothing minted",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan/plan-00000000000000000"),
        ),
        (
            "an id nothing minted, at the longest modelled length",
            format!(
                "arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan/plan-{}",
                "z".repeat(59)
            ),
        ),
        (
            "a stored plan's id under another Region",
            format!("arn:aws:drs:eu-central-1:{ACCOUNT}:recovery-plan/{id}"),
        ),
        (
            "a stored plan's id under another account",
            format!("arn:aws:drs:{REGION}:123456789012:recovery-plan/{id}"),
        ),
        (
            "another resource type of this service",
            format!(
                "arn:aws:drs:{REGION}:{ACCOUNT}:replication-configuration-template/\
                 rct-00000000000000000"
            ),
        ),
    ];

    for (case, plan_arn) in &absent {
        let created = create_step(
            &router,
            &json!({
                "recoveryPlanArn": plan_arn,
                "stepName": "Orphan",
                "configuration": server_config(1),
            }),
        )
        .await;
        let listed = list_steps(&router, plan_arn, None, None).await;
        for (operation, answer) in [("CreateRecoveryPlanStep", created), ("ListRecoveryPlanSteps", listed)] {
            assert_eq!(
                answer.status, 404,
                "case {case} ({operation}): expected 404 for {plan_arn:?}, got {answer:?}"
            );
            assert_eq!(
                answer.error_code.as_deref(),
                Some("ResourceNotFoundException"),
                "case {case} ({operation}): got {answer:?}"
            );
            assert_eq!(
                text(&answer, "resourceType"),
                "Recovery Plan",
                "case {case} ({operation}): wrong resourceType in {answer:?}"
            );
            assert_eq!(
                text(&answer, "resourceId"),
                *plan_arn,
                "case {case} ({operation}): resourceId must be the ARN the request named"
            );
            assert_eq!(
                text(&answer, "message"),
                not_found_message(plan_arn),
                "case {case} ({operation}): wrong message in {answer:?}"
            );
        }
    }

    // None of those refusals touched the plan that WAS minted.
    let listed = steps_of(&router, "the stored plan", &present).await;
    assert_eq!(
        listed.len(),
        1,
        "the stored plan must still hold exactly its step, got {listed:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 7 — the listing walks every step exactly once, at any page size
// ---------------------------------------------------------------------------

/// Whatever steps a plan holds and whatever page size the caller asks for, the walk
/// reports each step exactly once in step order, and a second walk reports the same
/// steps: the read changes nothing. The rows cross plan sizes (including a plan holding
/// no step at all) with the page sizes the model allows, from the smallest to the
/// largest.
#[tokio::test]
async fn every_step_of_a_plan_is_reported_exactly_once_at_any_page_size() {
    // `maxResults` is modelled `@range(min: 1, max: 1000)`; `None` is the request that
    // names none.
    let page_sizes: [Option<i64>; 5] = [None, Some(1), Some(2), Some(7), Some(1000)];

    for held in [0_usize, 1, 2, 5] {
        let (router, _engine) = composed();
        let plan_arn = create_plan(&router, "Walked").await;
        let mut created = Vec::new();
        for index in 0..held {
            created.push(anchor_step(&router, &plan_arn, &format!("Recover tier {index}")).await);
        }

        for max_results in page_sizes {
            let case = format!("{held} steps at maxResults {max_results:?}");
            let walked = walk(&router, &case, &plan_arn, max_results, held).await;
            let arns: Vec<String> = walked
                .iter()
                .map(|step| member(step, "recoveryPlanStepArn"))
                .collect();
            assert_eq!(
                arns, created,
                "case {case}: the walk must report every step exactly once, in step \
                 order, got {arns:?}"
            );
            assert_contiguous_orders(&case, &walked);

            let again = walk(&router, &case, &plan_arn, max_results, held).await;
            assert_eq!(
                again, walked,
                "case {case}: a second walk must report the same steps, got {again:?}"
            );
        }
    }
}

/// Walk the whole listing of one plan's steps at `max_results`, following every token
/// the service mints, and answer the steps it reported.
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    plan_arn: &str,
    max_results: Option<i64>,
    held: usize,
) -> Vec<Value> {
    let mut reported: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // Each page carries at least one step while any remain, so the walk cannot need
    // more calls than there are steps, plus the last page that mints no token.
    for _ in 0..=held.saturating_add(1) {
        let answer = list_steps(router, plan_arn, max_results, token.as_deref()).await;
        assert_eq!(answer.status, 200, "case {case}: got {answer:?}");
        let page = answer
            .member("recoveryPlanSteps")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: expected recoveryPlanSteps, got {answer:?}"))
            .clone();
        reported.extend(page);
        token = answer
            .member("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            return reported;
        }
    }
    panic!("case {case}: the walk of {held} steps did not end, reported {reported:?}");
}
