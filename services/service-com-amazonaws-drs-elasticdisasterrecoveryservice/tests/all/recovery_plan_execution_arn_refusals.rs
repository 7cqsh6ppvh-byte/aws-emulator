// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the two answers a `recoveryPlanExecutionArn` can get:
//! refused on the VALUE, or answered about the RESOURCE.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A value that does not address one Recovery Plan Execution is a fault in the
//!    request, not a resource that happens to be missing: an execution's ARN carries the
//!    execution resource type and ONE identifier segment, so a value naming another
//!    resource type, carrying no identifier, or carrying a further segment under the
//!    identifier is refused with HTTP 400 `ValidationException` echoing the value —
//!    BEFORE any lookup, which a live execution's own ARN with a segment appended shows:
//!    the refusal does not depend on what the store holds.
//! 2. An execution ARN this account holds no execution for is HTTP 404
//!    `ResourceNotFoundException` whose message is FIXED for that error class, whose
//!    `resourceId` is the execution's own identifier — the id the ARN addresses, never
//!    the whole ARN — and whose `resourceType` is the resource type's token.
//!
//! The harness (the router, `call_in`, `Answer`) is the one
//! `replication_configuration_template_lifecycle` builds, and the plan and execution the
//! rows address are created through the API by the helpers `recovery_plan_execution`
//! already carries.

use serde_json::Value;
use service_com_amazonaws_drs_elasticdisasterrecoveryservice::state::recovery_plan_executions::{
    invalid_arn_message, NOT_FOUND_MESSAGE, RESOURCE_TYPE,
};

use crate::recovery_plan_execution::{
    add_server_step, create_plan, execution_of, get_execution, member, start_plan,
};
use crate::replication_configuration_template_lifecycle::{call_in, drs_with_engine, Answer};

/// The Region every row signs for. Rows that pin an ARN's Region segment name another.
const REGION: &str = "ap-southeast-2";

/// A Region no row signs for: what makes an ARN carry a Region other than the caller's.
const OTHER_REGION: &str = "eu-central-1";

/// The account id every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`),
/// which every ARN it reports carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// An account id this emulator never presents: what makes an ARN carry an account other
/// than the emulated one. Twelve digits, as `AccountID` is modelled.
const OTHER_ACCOUNT: &str = "123456789012";

/// The message an answer carries, for an assertion that names the case.
fn message_of(answer: &Answer) -> String {
    answer
        .member("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A string member of an answer's body (`resourceId`, `resourceType`).
fn text(answer: &Answer, name: &str) -> String {
    answer
        .member(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The last segment of an ARN's resource path: the identifier of the resource it
/// addresses.
fn last_segment(arn: &str) -> &str {
    arn.rsplit_once('/')
        .unwrap_or_else(|| panic!("expected a path in the ARN {arn:?}"))
        .1
}

/// An execution ARN in the form this service reports one in: the execution resource
/// type, then the identifier, under `region` and `account`
/// (`crate::state::recovery_plan_executions::arn`).
fn execution_arn_in(region: &str, account: &str, execution_id: &str) -> String {
    format!("arn:aws:drs:{region}:{account}:recovery-plan-execution/{execution_id}")
}

/// The same, under the Region and account this suite's rows are served in.
fn execution_arn_of(execution_id: &str) -> String {
    execution_arn_in(REGION, ACCOUNT, execution_id)
}

/// A plan that can be executed, and one execution of it: the state every row below is
/// read against. Answers `(plan ARN, execution ARN)`.
async fn plan_with_one_execution(
    router: &smithy_server_runtime::MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    name: &str,
) -> (String, String) {
    let plan_arn = create_plan(router, REGION, name).await;
    add_server_step(router, engine, REGION, &plan_arn).await;
    let started = start_plan(router, REGION, &plan_arn, "DRILL", &[]).await;
    assert_eq!(
        started.status, 201,
        "the plan {name:?} is executed, got {started:?}"
    );
    let execution_arn = member(execution_of(&started), "recoveryPlanExecutionArn");
    assert!(
        !execution_arn.is_empty(),
        "the start reports the execution's ARN, got {started:?}"
    );
    (plan_arn, execution_arn)
}

// ---------------------------------------------------------------------------
// Rule 1 — a value that addresses no execution is refused on the value
// ---------------------------------------------------------------------------

/// Every `recoveryPlanExecutionArn` that addresses no single execution is HTTP 400
/// `ValidationException` echoing the value. The rows differ along WHAT makes it address
/// nothing: a segment appended under the identifier (on a LIVE execution's ARN, on an id
/// nothing minted, and twice over), a resource type with no identifier under it, an empty
/// identifier, and an ARN of another resource type of this service — a plan, a plan's
/// execution collection, and a source server.
#[tokio::test]
async fn an_arn_that_addresses_no_execution_is_refused_on_the_value() {
    let (router, engine) = drs_with_engine();
    let (plan_arn, execution_arn) =
        plan_with_one_execution(&router, &engine, "Refusals plan").await;
    let plan_id = last_segment(&plan_arn).to_string();
    let execution_id = last_segment(&execution_arn).to_string();

    let rows = [
        (
            "a segment appended under a LIVE execution's identifier",
            format!("{execution_arn}/extra"),
        ),
        (
            "a segment appended under an identifier nothing minted",
            format!("{}/extra", execution_arn_of("rpe-0123456789abcdef0")),
        ),
        (
            "two segments appended under a live execution's identifier",
            format!("{execution_arn}/extra/deeper"),
        ),
        (
            "the resource type with no identifier under it",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan-execution"),
        ),
        (
            "an empty identifier under the resource type",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:recovery-plan-execution/"),
        ),
        (
            "an ARN addressing a Recovery Plan rather than an execution",
            plan_arn.clone(),
        ),
        (
            "an ARN addressing a plan's executions as a sub-resource",
            format!("{plan_arn}/execution/{execution_id}"),
        ),
        (
            "an ARN addressing a source server",
            format!("arn:aws:drs:{REGION}:{ACCOUNT}:source-server/s-00000000000000001"),
        ),
    ];

    for (case, arn) in &rows {
        let answer = get_execution(&router, REGION, arn).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {answer:?}"
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some("ValidationException"),
            "case {case:?}: expected a ValidationException, got {answer:?}"
        );
        // The whole text, spelled out here rather than read off the constructor the
        // handler calls, so a change of wording fails this test instead of moving with
        // it. The one variable part is the value the request supplied, echoed verbatim.
        assert_eq!(
            message_of(&answer),
            format!("Invalid recovery plan execution ARN format: {arn}"),
            "case {case:?}: expected the refusal to echo the value, got {answer:?}"
        );
        assert_eq!(
            message_of(&answer),
            invalid_arn_message(arn),
            "case {case:?}: the service builds that refusal from one place, and this \
             suite pins its text"
        );
    }

    // The control: the execution those rows were built from is unaffected — the refusals
    // are decided on the value, so none of them reached, moved or removed it.
    let read = get_execution(&router, REGION, &execution_arn).await;
    assert_eq!(
        read.status, 200,
        "the live execution is still read back after every refusal, got {read:?}"
    );
    assert_eq!(
        member(execution_of(&read), "recoveryPlanExecutionArn"),
        execution_arn,
        "the live execution reads back under its own ARN, got {read:?}"
    );
    // And a plan the suite created is still the plan it was: nothing above wrote.
    let plan = call_in(
        &router,
        REGION,
        "GetRecoveryPlan",
        &serde_json::json!({"recoveryPlanArn": plan_arn}),
    )
    .await;
    assert_eq!(
        plan.status, 200,
        "the plan is still read back after every refusal, got {plan:?}"
    );
    assert_eq!(
        plan_id,
        last_segment(&plan_arn),
        "the plan's identifier is the last segment of its own ARN"
    );
}

// ---------------------------------------------------------------------------
// Rule 2 — an execution ARN nothing answers to reports the execution's identifier
// ---------------------------------------------------------------------------

/// Every well-formed execution ARN this account holds no execution for is HTTP 404
/// `ResourceNotFoundException` with the FIXED message of that error class, `resourceId`
/// set to the identifier the ARN addresses and `resourceType` set to the resource type's
/// token. The rows differ along WHY the ARN answers to no execution: an identifier
/// nothing minted (of the width this service mints one at, and shorter), an identifier of
/// another resource type, and a stored execution's identifier under another Region or
/// account.
#[tokio::test]
async fn an_execution_arn_nothing_answers_to_reports_the_execution_id() {
    let (router, engine) = drs_with_engine();
    let (plan_arn, execution_arn) = plan_with_one_execution(&router, &engine, "Unknown plan").await;
    let plan_id = last_segment(&plan_arn).to_string();
    let execution_id = last_segment(&execution_arn).to_string();

    let unminted = "rpe-0123456789abcdef0";
    let rows = [
        (
            "an identifier nothing minted",
            execution_arn_of(unminted),
            unminted.to_string(),
        ),
        (
            "a shorter identifier nothing minted",
            execution_arn_of("rpe-1"),
            "rpe-1".to_string(),
        ),
        (
            "the identifier of a plan, carried as an execution's",
            execution_arn_of(&plan_id),
            plan_id.clone(),
        ),
        (
            "a stored execution's identifier under another Region",
            execution_arn_in(OTHER_REGION, ACCOUNT, &execution_id),
            execution_id.clone(),
        ),
        (
            "a stored execution's identifier under another account",
            execution_arn_in(REGION, OTHER_ACCOUNT, &execution_id),
            execution_id.clone(),
        ),
        (
            "a stored execution's identifier under another partition",
            format!("arn:aws-us-gov:drs:{REGION}:{ACCOUNT}:recovery-plan-execution/{execution_id}"),
            execution_id.clone(),
        ),
    ];

    for (case, arn, expected_id) in &rows {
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
        // Fixed text for the error class: the same for every row, naming nothing of the
        // request. Spelled out here so a change of wording fails this test.
        assert_eq!(
            message_of(&answer),
            "Recovery plan execution not found.",
            "case {case:?}: expected the fixed not-found message, got {answer:?}"
        );
        assert_eq!(
            message_of(&answer),
            NOT_FOUND_MESSAGE,
            "case {case:?}: the service builds that refusal from one place, and this \
             suite pins its text"
        );
        assert_eq!(
            &text(&answer, "resourceId"),
            expected_id,
            "case {case:?}: resourceId must be the identifier the ARN addresses, not the \
             ARN, got {answer:?}"
        );
        assert_ne!(
            text(&answer, "resourceId"),
            *arn,
            "case {case:?}: resourceId must not be the whole ARN, got {answer:?}"
        );
        assert_eq!(
            text(&answer, "resourceType"),
            "RecoveryPlanExecution",
            "case {case:?}: wrong resourceType in {answer:?}"
        );
        assert_eq!(
            text(&answer, "resourceType"),
            RESOURCE_TYPE,
            "case {case:?}: the service names the resource type in one place, and this \
             suite pins its token"
        );
    }

    // The control: the execution this account DOES hold is served, under its own ARN and
    // signed for its own Region.
    let read = get_execution(&router, REGION, &execution_arn).await;
    assert_eq!(
        read.status, 200,
        "the stored execution is served under its own ARN, got {read:?}"
    );
}
