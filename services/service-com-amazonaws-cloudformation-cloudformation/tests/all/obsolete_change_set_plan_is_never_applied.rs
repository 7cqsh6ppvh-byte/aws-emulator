// SPDX-License-Identifier: CC0-1.0

//! The PLAN a superseded change set carries, after a sibling of it was executed.
//!
//! RULE: executing one change set of a stack applies THAT plan and no other — every other
//! outstanding plan of the stack is kept as a record whose `ExecutionStatus` is the modelled
//! `OBSOLETE` ("a change set might be ... in an OBSOLETE state because the stack was already
//! updated"), so it still resolves by its own ARN, an execution of it is refused with the
//! modelled `InvalidChangeSetStatusException` naming that status, and the configuration it
//! states never reaches the resources the stack manages. The NAME it was created under is no
//! longer one of the stack's change sets — that execution took them with it — so a request
//! naming it that way is answered the modelled `ChangeSetNotFound`. The stack stays open for
//! business: a plan created AFTER the execution is computed against the revision that execution
//! left and executes like any other.
//!
//! The rows below span what the rule generalises over — how many plans are outstanding, WHICH
//! of them is executed (the first, the middle, the last) and the values each states, including
//! both published bounds of the property they state — so the recorded call this suite was
//! written for (two plans, the second executed) is one row of it. Each row's queue is read back
//! in Amazon SQS, the service that OWNS it, so what is asserted about an unapplied plan is the
//! state of the resource itself rather than this service's account of it.
//!
//! Nothing here waits out a span: every wait polls for the CONDITION it is about.

use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use service_com_amazonaws_cloudformation_cloudformation::state::{
    change_set_status, execution_status, status,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{
    create_change_set, describe_change_set, execute_change_set, settle_the_store,
};
// The reader of a declared queue's visibility timeout this target already writes ONCE, in the
// suite that first needed it.
use crate::event_source_mapping_update_plan::queue_visibility;
use crate::harness::{
    create_stack, member, refusal, xml_text, SETTLE_DEADLINE, SETTLE_POLL_INTERVAL,
};
use crate::stack_lifecycle::describe_stack;

/// The parameter every template below takes the queue's visibility timeout from, and the
/// logical id it declares the queue under.
const TIMEOUT_PARAMETER: &str = "Timeout";
const LOGICAL_ID: &str = "Queue";

/// A router carrying CloudFormation and Amazon SQS on ONE engine — the shape
/// `core/router/src/lib.rs` mounts every service in — and the engine behind it, so a case can
/// make the transitions this store owes due instead of waiting them out.
fn router_with_sqs() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// The template every call of a row deploys: one queue whose visibility timeout comes from a
/// `Number` parameter, so two plans differ in nothing but the VALUE they state for it.
fn template(queue: &str) -> String {
    json!({
        "Parameters": {TIMEOUT_PARAMETER: {"Type": "Number"}},
        "Resources": {
            LOGICAL_ID: {
                "Type": "AWS::SQS::Queue",
                "Properties": {
                    "QueueName": queue,
                    "VisibilityTimeout": {"Ref": TIMEOUT_PARAMETER},
                },
            },
        },
    })
    .to_string()
}

/// One candidate plan: the name it is created under and the visibility timeout it states.
struct Candidate {
    name: &'static str,
    timeout: i64,
}

/// One row: a stack, the plans outstanding on it when one of them is executed, and which of
/// them that is.
struct Row {
    case: &'static str,
    stack: &'static str,
    queue: &'static str,
    /// The parameter value the stack is created with, which every candidate below changes.
    initial: i64,
    candidates: &'static [Candidate],
    /// The index in `candidates` of the plan this row EXECUTES; every other candidate is the
    /// plan it supersedes.
    executes: usize,
    /// A plan created AFTER that execution, which must execute like any other.
    afterwards: Candidate,
}

/// `AWS::SQS::Queue`'s `VisibilityTimeout` is "the length of time during which a message will
/// be unavailable after a message is delivered from the queue", in seconds, with a published
/// range of 0 to 43200 — the bounds the second row states.
const MIN_VISIBILITY_TIMEOUT: i64 = 0;
const MAX_VISIBILITY_TIMEOUT: i64 = 43_200;

const ROWS: &[Row] = &[
    Row {
        case: "two outstanding plans, the second executed",
        stack: "obsolete-plan-second",
        queue: "obsolete-plan-second-queue",
        initial: 30,
        candidates: &[
            Candidate {
                name: "plan-a",
                timeout: 40,
            },
            Candidate {
                name: "plan-b",
                timeout: 50,
            },
        ],
        executes: 1,
        afterwards: Candidate {
            name: "plan-c",
            timeout: 60,
        },
    },
    Row {
        case: "two outstanding plans at the published bounds, the first executed",
        stack: "obsolete-plan-bounds",
        queue: "obsolete-plan-bounds-queue",
        initial: 300,
        candidates: &[
            Candidate {
                name: "plan-low",
                timeout: MIN_VISIBILITY_TIMEOUT,
            },
            Candidate {
                name: "plan-high",
                timeout: MAX_VISIBILITY_TIMEOUT,
            },
        ],
        executes: 0,
        afterwards: Candidate {
            name: "plan-mid",
            timeout: 900,
        },
    },
    Row {
        case: "three outstanding plans, the middle one executed",
        stack: "obsolete-plan-middle",
        queue: "obsolete-plan-middle-queue",
        initial: 15,
        candidates: &[
            Candidate {
                name: "plan-left",
                timeout: 1,
            },
            Candidate {
                name: "plan-middle",
                timeout: MAX_VISIBILITY_TIMEOUT,
            },
            Candidate {
                name: "plan-right",
                timeout: 120,
            },
        ],
        executes: 1,
        afterwards: Candidate {
            name: "plan-after",
            timeout: 7,
        },
    },
];

/// The `Parameters` member one call states for the timeout parameter, spelled as an SDK sends
/// it.
fn timeout_parameter(timeout: i64) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", TIMEOUT_PARAMETER),
        member("Parameters.member.1.ParameterValue", &timeout.to_string()),
    ]
}

/// `CreateChangeSet` for an UPDATE of a stack that exists, stating one timeout, answered with
/// the ARN the record is addressed by.
async fn plan(router: &MultiServiceRouter, case: &str, row: &Row, candidate: &Candidate) -> String {
    let mut extra = vec![
        member("ChangeSetType", "UPDATE"),
        member("TemplateBody", &template(row.queue)),
    ];
    extra.extend(timeout_parameter(candidate.timeout));
    let (code, body) = create_change_set(router, row.stack, candidate.name, &extra).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the plan {} must be created, got {code} {body}",
        candidate.name
    );
    xml_text(&body, "Id").unwrap_or_else(|| {
        panic!("case {case:?}: CreateChangeSet must answer the change set's ARN, got {body}")
    })
}

/// Make everything this store owes due, then poll `stack` until it reports a status no
/// operation is in flight in, and answer that status.
///
/// The shared waiter ([`crate::harness::settled_stack_status`]) waits each transition's span
/// OUT; this suite drives several deployments per row, so each round makes what the store owes
/// due ([`settle_the_store`]) before looking again. What is waited for is the CONDITION either
/// way — a status no operation is in flight in — never a span of the clock.
async fn settled_stack(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    stack: &str,
) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        settle_the_store(router, engine).await;
        let (code, body) = describe_stack(router, stack).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the stack {stack} must stay describable, got {code} {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if !reported.is_empty() && !reported.ends_with("_IN_PROGRESS") {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack} to settle, it still reports {reported:?}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// The same waiting, for one change set's own creation: the `(Status, ExecutionStatus)` it
/// reports once that creation has concluded, addressed by its own ARN.
async fn settled_plan(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    change_set: &str,
) -> (String, String) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        settle_the_store(router, engine).await;
        let (reported_status, reported_execution) = described(router, case, change_set).await;
        if reported_status != change_set_status::CREATE_PENDING
            && reported_status != change_set_status::CREATE_IN_PROGRESS
        {
            return (reported_status, reported_execution);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {change_set} to settle, it still reports \
             {reported_status:?}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }
}

/// The `(Status, ExecutionStatus)` one `DescribeChangeSet` reports for a change set addressed
/// by its own ARN, asserting it is still addressable at all.
async fn described(router: &MultiServiceRouter, case: &str, change_set: &str) -> (String, String) {
    let (code, body) = describe_change_set(router, change_set, None).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected {change_set} to stay describable, got {code} {body}"
    );
    (
        xml_text(&body, "Status").unwrap_or_default(),
        xml_text(&body, "ExecutionStatus").unwrap_or_default(),
    )
}

/// Assert that `change_set` — addressed by its own ARN ALONE, as a client holding nothing but
/// its id addresses it — is the superseded record the execution left: readable, `OBSOLETE`, and
/// refused execution on that very status.
///
/// `executed_change_set_obsoletes_siblings.rs` asks the same of a record addressed by NAME
/// inside its stack, over the states a sibling's own creation can leave it in; what this suite
/// adds is the ARN-addressed reading and what became of the PLAN.
async fn assert_obsolete(router: &MultiServiceRouter, case: &str, change_set_id: &str) {
    let (reported_status, reported_execution) = described(router, case, change_set_id).await;
    assert_eq!(
        (reported_status.as_str(), reported_execution.as_str()),
        (
            change_set_status::CREATE_COMPLETE,
            execution_status::OBSOLETE
        ),
        "case {case:?}: expected the superseded plan to report ({:?}, {:?}), got \
         ({reported_status:?}, {reported_execution:?})",
        change_set_status::CREATE_COMPLETE,
        execution_status::OBSOLETE
    );
    let expected = format!(
        "ChangeSet [{change_set_id}] cannot be executed in its current execution status of [{}]",
        execution_status::OBSOLETE
    );
    let (code, body) = execute_change_set(router, change_set_id, None).await;
    assert_eq!(
        (code, refusal(&body)),
        (
            400,
            ("InvalidChangeSetStatus".to_string(), expected.clone())
        ),
        "case {case:?}: expected the execution of the superseded plan to be refused with \
         {expected:?}, got {code} {body}"
    );
}

#[tokio::test]
async fn a_superseded_plan_stays_readable_and_is_never_applied() {
    let (router, engine) = router_with_sqs();
    for row in ROWS {
        let case = row.case;
        let (code, body) = create_stack(
            &router,
            row.stack,
            &template(row.queue),
            &timeout_parameter(row.initial),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the stack must be created, got {code} {body}"
        );
        let settled = settled_stack(&router, &engine, case, row.stack).await;
        assert_eq!(
            settled,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the stack to settle {}, got {settled:?}",
            status::CREATE_COMPLETE
        );
        let deployed = queue_visibility(&router, case, row.queue).await;
        assert_eq!(
            deployed, row.initial,
            "case {case:?}: expected the created queue to carry the stack's own parameter \
             value, got {deployed:?}"
        );

        // Every candidate plan is outstanding and ready to execute: each was computed against
        // the revision the stack carries now.
        let mut ids = Vec::new();
        for candidate in row.candidates {
            ids.push(plan(&router, case, row, candidate).await);
        }
        for (candidate, id) in row.candidates.iter().zip(&ids) {
            let (reported_status, reported_execution) =
                settled_plan(&router, &engine, case, id).await;
            assert_eq!(
                (reported_status.as_str(), reported_execution.as_str()),
                (
                    change_set_status::CREATE_COMPLETE,
                    execution_status::AVAILABLE
                ),
                "case {case:?}: expected the plan {} to be ready to execute, got \
                 ({reported_status:?}, {reported_execution:?})",
                candidate.name
            );
        }

        // ONE of them is executed, and the stack takes exactly the value THAT plan states.
        let executed = &row.candidates[row.executes];
        let (code, body) = execute_change_set(&router, &ids[row.executes], None).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the plan {} must execute, got {code} {body}",
            executed.name
        );
        let settled = settled_stack(&router, &engine, case, row.stack).await;
        assert_eq!(
            settled,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the executed plan to update the stack, got {settled:?}"
        );
        let (_, reported_execution) = described(&router, case, &ids[row.executes]).await;
        assert_eq!(
            reported_execution,
            execution_status::EXECUTE_COMPLETE,
            "case {case:?}: expected the executed plan to report {:?}, got \
             {reported_execution:?}",
            execution_status::EXECUTE_COMPLETE
        );
        let deployed = queue_visibility(&router, case, row.queue).await;
        assert_eq!(
            deployed, executed.timeout,
            "case {case:?}: expected the queue to carry the EXECUTED plan's value, got \
             {deployed:?}"
        );

        // ...and every plan it superseded is still a record, in the status that says nothing
        // can execute it any more — by its ARN, which is what names it once the name it was
        // created under is no longer one of the stack's.
        for (index, candidate) in row.candidates.iter().enumerate() {
            if index == row.executes {
                continue;
            }
            assert_obsolete(&router, case, &ids[index]).await;
            let (code, body) = describe_change_set(&router, candidate.name, Some(row.stack)).await;
            let not_found = format!("ChangeSet [{}] does not exist", candidate.name);
            assert_eq!(
                (code, crate::harness::refusal(&body)),
                (404, ("ChangeSetNotFound".to_string(), not_found.clone())),
                "case {case:?}: expected the superseded plan {}'s name to be answered \
                 {not_found:?}, got {code} {body}",
                candidate.name
            );
            // The refused execution applied nothing: the queue still carries the value the
            // executed plan put in force, not the one the superseded plan states.
            let deployed = queue_visibility(&router, case, row.queue).await;
            assert_eq!(
                deployed, executed.timeout,
                "case {case:?}: expected the superseded plan {} to leave the queue alone, got \
                 {deployed:?}",
                candidate.name
            );
        }

        // The stack is still open for business: a plan created AFTER the execution is computed
        // against the revision it left and executes like any other.
        let afterwards = plan(&router, case, row, &row.afterwards).await;
        let (reported_status, reported_execution) =
            settled_plan(&router, &engine, case, &afterwards).await;
        assert_eq!(
            (reported_status.as_str(), reported_execution.as_str()),
            (
                change_set_status::CREATE_COMPLETE,
                execution_status::AVAILABLE
            ),
            "case {case:?}: expected a plan created after the execution to be ready, got \
             ({reported_status:?}, {reported_execution:?})"
        );
        let (code, body) = execute_change_set(&router, &afterwards, None).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the plan created afterwards must execute, got {code} {body}"
        );
        let settled = settled_stack(&router, &engine, case, row.stack).await;
        assert_eq!(
            settled,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the later plan to update the stack, got {settled:?}"
        );
        let deployed = queue_visibility(&router, case, row.queue).await;
        assert_eq!(
            deployed, row.afterwards.timeout,
            "case {case:?}: expected the queue to carry the later plan's value, got {deployed:?}"
        );

        // ...and the plans the FIRST execution superseded are where it left them: this second
        // execution found no plan of theirs to supersede again.
        for (index, _) in row.candidates.iter().enumerate() {
            if index == row.executes {
                continue;
            }
            assert_obsolete(&router, case, &ids[index]).await;
        }
    }
}
