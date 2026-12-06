// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for enumerating the DRS Recovery Plan Executions this account
//! holds.
//!
//! Every test drives the service the way the router does — one buffered
//! `http::Request` per call through `MultiServiceRouter::dispatch` — so what is asserted
//! is the wire behaviour (status, error code, JSON body), not a handler's Rust return
//! value. The harness (the router, `call_in`, `Answer`) is the one
//! `replication_configuration_template_lifecycle` builds; the plans, the steps and the
//! executions are built through the API, and the engine is read or written directly only
//! where a rule is about what the store holds, or where it needs an execution in a given
//! status without waiting for the span the store owes it at.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! 1. The enumeration walks every execution the store holds EXACTLY once, in a stable
//!    order (the order the executions were started in), whatever page size the caller
//!    asks for, and it changes nothing a later caller sees. A store holding no execution
//!    reports an empty list and no token.
//! 2. `recoveryPlanArn` and `status` narrow the selection to the executions whose member
//!    equals them, and a request naming both takes the executions matching both. The
//!    status a page is selected by is the status that page reports, and a status no
//!    stored execution is in selects nothing.
//! 3. A `recoveryPlanArn` this account holds no plan for — one never minted, a stored
//!    plan's id under another Region, account or resource type, or a plan that has been
//!    deleted — is 404 `ResourceNotFoundException` naming the plan the ARN addresses,
//!    and changes nothing: the executions that plan did start are still enumerated by a
//!    request that scopes to no plan.
//! 4. A listed execution is the SAME execution the single-execution read reports: every
//!    member the summary carries equals that execution's, and the summary carries
//!    exactly the members the model gives it.
//! 5. A `nextToken` this operation did not mint — a string that decodes to nothing, or a
//!    token another paginated operation minted — is refused as a 400
//!    `ValidationException` naming `nextToken`, and a `maxResults` outside the modelled
//!    range is refused too; neither changes the store.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::ops::types::RECOVERY_PLAN_EXECUTION_MODE_VALUES;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::ops::types::RECOVERY_PLAN_EXECUTION_STATUS_VALUES;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::recovery_plan_executions::{
    STATUS_CREATED, STATUS_FAILED,
};
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::PAGE_LIMIT;
use smithy_server_runtime::MultiServiceRouter;

use crate::recovery_plan_execution::{
    add_server_step, create_plan, execution_of, get_execution, member, settle_in, settle_now,
    start_plan, stored_executions,
};
use crate::recovery_plan_lifecycle::{not_found_message, stored_plans};
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine, Answer};

/// The Region every request in this suite signs for.
const REGION: &str = "eu-west-1";

/// The members the model gives `RecoveryPlanExecutionSummary`: five required and
/// `errorDetail`, which only a finished execution carries
/// (`smithy_query(query="shape", shape="RecoveryPlanExecutionSummary")`).
const SUMMARY_MEMBERS: [&str; 6] = [
    "recoveryPlanExecutionArn",
    "recoveryPlanArn",
    "mode",
    "status",
    "startedAt",
    "errorDetail",
];

/// Far enough ahead that the transition the clock owes an execution does not fall due
/// while a case about a non-terminal execution runs, however slow the host is.
const HELD_RUNNING: Duration = Duration::from_secs(3600);

/// `POST /ListRecoveryPlanExecutions` with `body`.
async fn list(router: &MultiServiceRouter, body: &Value) -> Answer {
    call_in(router, REGION, "ListRecoveryPlanExecutions", body).await
}

/// The `recoveryPlanExecutions` list of an answer — modelled required, so an answer
/// without it is a failure rather than an empty page.
fn executions_of(answer: &Answer) -> &Vec<Value> {
    answer
        .member("recoveryPlanExecutions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a recoveryPlanExecutions list, got {answer:?}"))
}

/// The ARN a reported summary carries.
fn arn_of(summary: &Value) -> String {
    summary
        .get("recoveryPlanExecutionArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a recoveryPlanExecutionArn, got {summary}"))
        .to_string()
}

/// A plan that has an execution to start: one holding a `SERVER` step, which is the step
/// type that recovers source servers.
async fn executable_plan(
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    name: &str,
) -> String {
    let plan_arn = create_plan(router, REGION, name).await;
    add_server_step(router, engine, REGION, &plan_arn).await;
    plan_arn
}

/// Start one execution of `plan_arn` and answer its ARN.
async fn start_execution(router: &MultiServiceRouter, plan_arn: &str, mode: &str) -> String {
    let answer = start_plan(router, REGION, plan_arn, mode, &[]).await;
    assert_eq!(
        answer.status, 201,
        "start an execution of {plan_arn} in {mode}: expected 201, got {answer:?}"
    );
    let arn = member(execution_of(&answer), "recoveryPlanExecutionArn");
    assert!(
        !arn.is_empty(),
        "start an execution of {plan_arn}: expected an ARN, got {answer:?}"
    );
    arn
}

/// The id a plan's ARN carries.
fn plan_id_of(plan_arn: &str) -> &str {
    plan_arn
        .split_once(":recovery-plan/")
        .unwrap_or_else(|| panic!("expected a recovery-plan ARN, got {plan_arn:?}"))
        .1
}

/// Walk the whole enumeration at `max_results`, following `nextToken` to the end, and
/// answer every summary reported, in the order reported.
///
/// The walk is bounded by the number of executions the store holds plus one: a page
/// carries at least one execution while any remain, so a correct enumeration cannot need
/// more steps than that — and a token that resumed in the wrong place is caught here
/// rather than looping forever.
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    max_results: Option<i64>,
    stored: usize,
) -> Vec<Value> {
    let expected_page = usize::try_from(
        max_results
            .unwrap_or(i64::from(PAGE_LIMIT))
            .min(i64::from(PAGE_LIMIT)),
    )
    .expect("a page size in 1..=PAGE_LIMIT fits in usize");

    let mut reported: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    for step in 0..=stored + 1 {
        let mut body = json!({});
        if let Some(max_results) = max_results {
            body["maxResults"] = json!(max_results);
        }
        if let Some(token) = &token {
            body["nextToken"] = json!(token);
        }
        let answer = list(router, &body).await;
        assert_eq!(
            answer.status, 200,
            "case {case}, page {step}: expected 200, got {answer:?}"
        );
        let page = executions_of(&answer);
        assert!(
            page.len() <= expected_page,
            "case {case}, page {step}: a page carries at most {expected_page} executions, got {}",
            page.len()
        );
        reported.extend(page.iter().cloned());
        token = answer
            .member("nextToken")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        match &token {
            // A token is minted only when an execution actually follows, so the page
            // that carries one is full.
            Some(_) => assert_eq!(
                page.len(),
                expected_page,
                "case {case}, page {step}: a page followed by a token must be full, got \
                 {answer:?}"
            ),
            None => return reported,
        }
    }
    panic!(
        "case {case}: the enumeration of {stored} executions did not end, reported {} summaries",
        reported.len()
    )
}

// ---------------------------------------------------------------------------
// Rule 1 — every execution exactly once, in start order, at any page size
// ---------------------------------------------------------------------------

/// Whatever the store holds and whatever page size the caller asks for, the walk reports
/// each stored execution exactly once in the order the executions were started, and a
/// second walk reports the same executions: the read changes nothing. The rows cross
/// store sizes (including a store holding none, one, and more executions than the
/// smallest pages carry) with the page sizes the model allows, from the smallest to the
/// largest.
#[tokio::test]
async fn every_stored_execution_is_reported_exactly_once_at_any_page_size() {
    // `maxResults` is modelled `@range(min: 1, max: 1000)`; `None` is the request that
    // names none.
    let page_sizes: [Option<i64>; 6] = [None, Some(1), Some(2), Some(3), Some(100), Some(1000)];

    for stored in [0_usize, 1, 2, 5] {
        let (router, engine) = drs_with_engine();
        let mut started: Vec<String> = Vec::new();
        if stored > 0 {
            let plan_arn = executable_plan(&router, &engine, "Plan for the walk").await;
            for index in 0..stored {
                // A plan takes no second execution while one of its own is still
                // running, so each execution is settled before the next is started —
                // the mode alternating over the model's own value set.
                let mode = RECOVERY_PLAN_EXECUTION_MODE_VALUES
                    [index % RECOVERY_PLAN_EXECUTION_MODE_VALUES.len()];
                let arn = start_execution(&router, &plan_arn, mode).await;
                settle_now(&engine, &arn);
                started.push(arn);
            }
        }

        for max_results in page_sizes {
            let case = format!("{stored} executions at maxResults {max_results:?}");
            let reported = walk(&router, &case, max_results, stored).await;
            let reported_arns: Vec<String> = reported.iter().map(arn_of).collect();
            assert_eq!(
                reported_arns, started,
                "case {case}: the walk must report every stored execution exactly once, in \
                 start order, got {reported_arns:?}"
            );
            assert_eq!(
                reported_arns.iter().collect::<BTreeSet<_>>().len(),
                started.len(),
                "case {case}: no execution may be reported twice, got {reported_arns:?}"
            );

            // The walk is a read: the store it walked is the store it leaves.
            let again = walk(&router, &case, max_results, stored).await;
            assert_eq!(
                again, reported,
                "case {case}: a second walk must report the same executions, got {again:?}"
            );
            assert_eq!(
                stored_executions(&engine),
                stored,
                "case {case}: enumerating the executions must store nothing"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 2 — the filters select, and select together
// ---------------------------------------------------------------------------

/// Each filter narrows the selection to the executions whose member equals it, and a
/// request naming both takes the executions matching both. The rows cross the two
/// filters: neither, each alone, and both — over a store holding executions of two
/// plans, in both of the statuses an execution of this service reports.
#[tokio::test]
async fn each_filter_selects_the_executions_whose_member_equals_it() {
    let (router, engine) = drs_with_engine();
    let plan_one = executable_plan(&router, &engine, "First plan").await;
    let plan_two = executable_plan(&router, &engine, "Second plan").await;

    // The first execution of the first plan has reached its terminal status; the other
    // two are held in the status they were accepted in, so no case depends on how fast
    // the host runs.
    let settled = start_execution(&router, &plan_one, "DRILL").await;
    settle_now(&engine, &settled);
    let running_one = start_execution(&router, &plan_one, "RECOVERY").await;
    settle_in(&engine, &running_one, HELD_RUNNING);
    let running_two = start_execution(&router, &plan_two, "DRILL").await;
    settle_in(&engine, &running_two, HELD_RUNNING);

    let rows: Vec<(&str, Value, Vec<&String>)> = vec![
        (
            "no filter",
            json!({}),
            vec![&settled, &running_one, &running_two],
        ),
        (
            "the first plan",
            json!({"recoveryPlanArn": plan_one}),
            vec![&settled, &running_one],
        ),
        (
            "the second plan",
            json!({"recoveryPlanArn": plan_two}),
            vec![&running_two],
        ),
        (
            "a non-terminal status",
            json!({"status": STATUS_CREATED}),
            vec![&running_one, &running_two],
        ),
        (
            "a terminal status",
            json!({"status": STATUS_FAILED}),
            vec![&settled],
        ),
        (
            "the first plan and a terminal status",
            json!({"recoveryPlanArn": plan_one, "status": STATUS_FAILED}),
            vec![&settled],
        ),
        (
            "the first plan and a non-terminal status",
            json!({"recoveryPlanArn": plan_one, "status": STATUS_CREATED}),
            vec![&running_one],
        ),
        (
            "the second plan in a status none of its executions is in",
            json!({"recoveryPlanArn": plan_two, "status": STATUS_FAILED}),
            vec![],
        ),
    ];

    for (case, body, expected) in &rows {
        let answer = list(&router, body).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200, got {answer:?}"
        );
        let reported: Vec<String> = executions_of(&answer).iter().map(arn_of).collect();
        let wanted: Vec<String> = expected.iter().map(|arn| (*arn).clone()).collect();
        assert_eq!(
            reported, wanted,
            "case {case}: expected {wanted:?}, got {reported:?}"
        );
    }

    // The status filter is covered at EVERY value of the model's own
    // `RecoveryPlanExecutionStatus` set, and what it must select is read off the
    // statuses the unfiltered enumeration reports — so a filter can neither select an
    // execution reported in another status nor drop one reported in this one.
    let all = list(&router, &json!({})).await;
    assert_eq!(all.status, 200, "the unfiltered read: got {all:?}");
    let reported_statuses: Vec<(String, String)> = executions_of(&all)
        .iter()
        .map(|summary| (arn_of(summary), member(summary, "status")))
        .collect();
    for status in RECOVERY_PLAN_EXECUTION_STATUS_VALUES {
        let answer = list(&router, &json!({"status": status})).await;
        assert_eq!(
            answer.status, 200,
            "case status {status}: expected 200, got {answer:?}"
        );
        let reported: Vec<String> = executions_of(&answer).iter().map(arn_of).collect();
        let wanted: Vec<String> = reported_statuses
            .iter()
            .filter(|(_, reported)| reported == status)
            .map(|(arn, _)| arn.clone())
            .collect();
        assert_eq!(
            reported, wanted,
            "case status {status}: expected {wanted:?}, got {reported:?}"
        );
    }

    assert_eq!(
        stored_executions(&engine),
        3,
        "enumerating the executions must store nothing"
    );
}

// ---------------------------------------------------------------------------
// Rule 3 — an ARN this account holds no plan for is the missing plan
// ---------------------------------------------------------------------------

/// A `recoveryPlanArn` this account holds no plan for is refused as the missing plan it
/// names, with HTTP 404 `ResourceNotFoundException`, and nothing changes. The rows are
/// ARNs no plan answers to for different reasons: an id never minted, a stored plan's id
/// under another Region, another account or another resource type, and a plan that has
/// been deleted.
#[tokio::test]
async fn a_plan_this_account_does_not_hold_is_not_found() {
    let (router, engine) = drs_with_engine();
    let plan_arn = executable_plan(&router, &engine, "Live plan").await;
    let doomed_arn = executable_plan(&router, &engine, "Doomed plan").await;

    let held = start_execution(&router, &plan_arn, "DRILL").await;
    settle_in(&engine, &held, HELD_RUNNING);
    // The plan about to be deleted started one too: an execution is its own resource, so
    // deleting its plan leaves it in the store — and the enumeration still reports it.
    let orphan = start_execution(&router, &doomed_arn, "DRILL").await;
    settle_in(&engine, &orphan, HELD_RUNNING);

    let deleted = call_in(
        &router,
        REGION,
        "DeleteRecoveryPlan",
        &json!({"recoveryPlanArn": doomed_arn}),
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "deleting {doomed_arn}: expected 200, got {deleted:?}"
    );

    let live_id = plan_id_of(&plan_arn);
    let rows: Vec<(&str, String)> = vec![
        (
            "a plan id never minted",
            ::engine::emulator_arn("drs", REGION, "recovery-plan/plan-00000000000000000"),
        ),
        (
            "a stored plan's id under another Region",
            ::engine::emulator_arn("drs", "us-east-1", &format!("recovery-plan/{live_id}")),
        ),
        (
            "a stored plan's id under another account",
            format!("arn:aws:drs:{REGION}:123456789012:recovery-plan/{live_id}"),
        ),
        (
            "a stored plan's id under another resource type",
            ::engine::emulator_arn(
                "drs",
                REGION,
                &format!("recovery-plan-execution/{live_id}"),
            ),
        ),
        ("a plan that has been deleted", doomed_arn.clone()),
    ];

    let stored = stored_executions(&engine);
    let plans = stored_plans(&engine);
    for (case, arn) in &rows {
        let answer = list(&router, &json!({"recoveryPlanArn": arn})).await;
        assert_eq!(
            answer.status, 404,
            "case {case}: expected 404 for {arn}, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case}: expected ResourceNotFoundException, got {answer:?}"
        );
        assert_eq!(
            answer.member("message").and_then(Value::as_str),
            Some(not_found_message(arn).as_str()),
            "case {case}: expected the plan to be named, got {answer:?}"
        );
        assert_eq!(
            answer.member("resourceId").and_then(Value::as_str),
            Some(arn.as_str()),
            "case {case}: expected the refusal to report the plan it addressed, got {answer:?}"
        );
        assert_eq!(
            answer.member("resourceType").and_then(Value::as_str),
            Some("Recovery Plan"),
            "case {case}: expected the refusal to report the resource type, got {answer:?}"
        );
        assert_eq!(
            stored_executions(&engine),
            stored,
            "case {case}: a refused read must change nothing"
        );
        assert_eq!(
            stored_plans(&engine),
            plans,
            "case {case}: a refused read must change nothing"
        );
    }

    // The refusals are about the plan, not about the executions: a request that scopes
    // to no plan still reports both executions, the deleted plan's included.
    let all = list(&router, &json!({})).await;
    assert_eq!(all.status, 200, "the unfiltered read: got {all:?}");
    let reported: Vec<String> = executions_of(&all).iter().map(arn_of).collect();
    assert_eq!(
        reported,
        vec![held.clone(), orphan.clone()],
        "the enumeration must report every stored execution, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 4 — a listed execution is the execution the read reports
// ---------------------------------------------------------------------------

/// Every member a listed summary carries equals the one `GetRecoveryPlanExecution`
/// reports for the same execution, and the summary carries exactly the members the model
/// gives it. The rows span the statuses an execution of this service reports, since
/// `errorDetail` is a member only a finished execution carries.
#[tokio::test]
async fn a_listed_execution_is_the_execution_the_read_reports() {
    let (router, engine) = drs_with_engine();
    let plan_arn = executable_plan(&router, &engine, "Reported plan").await;

    let settled = start_execution(&router, &plan_arn, "DRILL").await;
    settle_now(&engine, &settled);
    let running = start_execution(&router, &plan_arn, "RECOVERY").await;
    settle_in(&engine, &running, HELD_RUNNING);

    let rows: [(&str, &str, &str); 2] = [
        ("a finished execution", &settled, STATUS_FAILED),
        ("a running execution", &running, STATUS_CREATED),
    ];

    let answer = list(&router, &json!({})).await;
    assert_eq!(answer.status, 200, "the enumeration: got {answer:?}");
    let summaries = executions_of(&answer).clone();

    for (case, execution_arn, expected_status) in rows {
        let summary = summaries
            .iter()
            .find(|summary| arn_of(summary) == execution_arn)
            .unwrap_or_else(|| panic!("case {case}: {execution_arn} must be listed"));
        assert_eq!(
            member(summary, "status"),
            expected_status,
            "case {case}: expected the status {expected_status}, got {summary}"
        );

        let read = get_execution(&router, REGION, execution_arn).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected the listed execution to read back, got {read:?}"
        );
        let execution = execution_of(&read);
        for name in SUMMARY_MEMBERS {
            assert_eq!(
                summary.get(name),
                execution.get(name),
                "case {case}: the listed {name} must be the stored one, got {summary} and \
                 {execution}"
            );
        }

        let unmodelled: Vec<&String> = summary
            .as_object()
            .unwrap_or_else(|| panic!("case {case}: expected a summary object, got {summary}"))
            .keys()
            .filter(|name| !SUMMARY_MEMBERS.contains(&name.as_str()))
            .collect();
        assert!(
            unmodelled.is_empty(),
            "case {case}: a summary carries only the members the model gives it, got \
             {unmodelled:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 5 — a token this operation did not mint, and a page size out of range
// ---------------------------------------------------------------------------

/// A `nextToken` this operation did not mint is refused with HTTP 400
/// `ValidationException` naming `nextToken`, and a `maxResults` outside the modelled
/// range is refused with 400 as well. Neither changes the store, and the enumeration
/// still walks every execution afterwards. The rows are tokens absent for different
/// reasons: a string that decodes to nothing, an empty one, one of the greatest modelled
/// length, and a token another paginated operation of this service minted.
#[tokio::test]
async fn a_token_this_operation_did_not_mint_is_refused() {
    let (router, engine) = drs_with_engine();
    let plan_arn = executable_plan(&router, &engine, "Token plan").await;

    let first = start_execution(&router, &plan_arn, "DRILL").await;
    settle_now(&engine, &first);
    let second = start_execution(&router, &plan_arn, "RECOVERY").await;
    settle_in(&engine, &second, HELD_RUNNING);
    let started = vec![first, second];

    // A token another paginated operation minted, over its own collection: the account
    // holds two plans once a second one is created, so its enumeration mints one.
    create_plan(&router, REGION, "Another plan").await;
    let plans = call_in(
        &router,
        REGION,
        "ListRecoveryPlans",
        &json!({"maxResults": 1}),
    )
    .await;
    assert_eq!(plans.status, 200, "the plan enumeration: got {plans:?}");
    let foreign = plans
        .member("nextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a token over two plans, got {plans:?}"))
        .to_string();

    let refused: Vec<(&str, String)> = vec![
        ("a token that decodes to nothing", "not a token".to_string()),
        ("an empty token", String::new()),
        ("a token of the greatest modelled length", "t".repeat(2048)),
        ("a token another paginated operation minted", foreign),
    ];
    let stored = stored_executions(&engine);
    for (case, token) in &refused {
        let answer = list(&router, &json!({"nextToken": token})).await;
        assert_eq!(
            answer.status, 400,
            "case {case}: expected 400 for {token:?}, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ValidationException"),
            "case {case}: expected ValidationException, got {answer:?}"
        );
        let named = answer
            .member("fieldList")
            .and_then(Value::as_array)
            .is_some_and(|fields| {
                fields
                    .iter()
                    .any(|field| field.get("name") == Some(&json!("nextToken")))
            });
        assert!(
            named,
            "case {case}: the refusal must name nextToken, got {answer:?}"
        );
        assert_eq!(
            stored_executions(&engine),
            stored,
            "case {case}: a refused read must store nothing"
        );
    }

    // `maxResults` is modelled `@range(min: 1, max: 1000)`: each published bound is
    // served and one past it is refused.
    for max_results in [1, 1000] {
        let answer = list(&router, &json!({"maxResults": max_results})).await;
        assert_eq!(
            answer.status, 200,
            "case maxResults {max_results} (at the bound): got {answer:?}"
        );
    }
    for max_results in [0, 1001] {
        let answer = list(&router, &json!({"maxResults": max_results})).await;
        assert_eq!(
            answer.status, 400,
            "case maxResults {max_results} (past the bound): expected 400, got {answer:?}"
        );
    }

    // Every refusal left the enumeration working.
    let reported = walk(&router, "after the refusals", None, started.len()).await;
    let reported_arns: Vec<String> = reported.iter().map(arn_of).collect();
    assert_eq!(
        reported_arns, started,
        "a refused read must leave the enumeration reporting the stored executions"
    );
}
