// SPDX-License-Identifier: CC0-1.0

//! The ROLLBACK a stack lives through as an operation of its own, and what the stack then
//! reports about it, end to end over the awsQuery wire.
//!
//! RULE under test: **a rollback is a stack operation of its own — "an operation is any
//! action performed on a stack, including stack lifecycle actions (Create, Update, Delete,
//! Rollback), change set creation, nested stack creation, and automatic rollbacks triggered
//! by failures. Each operation has a unique identifier (Operation ID) and represents a
//! discrete change attempt on the stack" (`DescribeEvents`) — so it carries an id of its own
//! whoever opened it, and `Stack$LastOperations` ("information about the most recent
//! operations performed on this stack") reports it ahead of the operation whose failure it
//! reverted, the two being one attempt; a stack whose rollback DISPOSED of its resources
//! reports the instant of that disposal as its `DeletionTime` ("the time the stack was
//! deleted"), exactly as a completed deletion does.**
//!
//! Why it matters: every recovery decision is keyed on what the stack last lived through. A
//! stack that reports only the operation that failed leaves a caller unable to tell whether
//! the rollback ran at all, and a rolled-back create that reports no deletion time is read as
//! a live stack by the inactive-stack filtering a review flow does.
//!
//! The rows differ along what the rule generalises over: WHICH operation was rolled back (a
//! create, which has no stable state to go back to, and an update, which has), WHO opened the
//! rollback (the failure that owed one, and a caller asking for one through `RollbackStack`
//! after `DisableRollback` kept the failed state), how many failed attempts the stack lived
//! through before the rollback, and the stacks that lived through no rollback at all — a
//! create and an update that completed — which report that one operation alone rather than
//! their whole history.
//!
//! Every row drives the real request path, waits for the CONDITION (the stack reporting a
//! status that is no operation in flight) and reads what it asserts through both readers of a
//! stack's summary members, `DescribeStacks` and `ListStacks`, so the two cannot disagree.

use serde_json::json;
use service_com_amazonaws_cloudformation_cloudformation::state::{operation_type, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{settled_stack_status, REGION};
use crate::stack_lifecycle::{call, create_stack, describe_stack, member, router, xml_texts};
use crate::stack_resources::is_iso8601_instant;
use crate::update_rollback_recovery::{parameter, template, template_with_an_unsignalled_gate};

/// One row: how the stack got where it is, and what it then reports about the operations it
/// lived through.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The template the stack is created from.
    created: String,
    /// The template an update then submits, for a row whose UPDATE is the operation that
    /// matters; `None` for a row that only creates.
    updated: Option<String>,
    /// Whether that update asks for the failed state to be KEPT (`DisableRollback`), so the
    /// rollback is the one the caller then asks for with `RollbackStack` rather than the one
    /// the failure owed.
    requests_the_rollback: bool,
    /// The template a SECOND update submits on the stack the first one left failed, which
    /// fails and keeps its state too — for the row that pins WHICH of a stack's failed
    /// attempts the rollback reverts; `None` for every other row.
    fails_again: Option<String>,
    /// The `StackStatus` the stack settles on.
    settles_on: &'static str,
    /// The `OperationType` of each entry `LastOperations` must report, newest first.
    operations: &'static [&'static str],
    /// Whether the stack reports a `DeletionTime`.
    deletion_time: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // A create whose wait nothing signals: the failure owes a rollback, which removes
            // what the create had made and leaves the stack holding nothing.
            case: "a failed create, rolled back by the failure that owed it",
            stack: "rollback-ops-create",
            created: template_with_an_unsignalled_gate(
                json!({"Param": parameter("/rollback-ops/create", "made")}),
            ),
            updated: None,
            requests_the_rollback: false,
            fails_again: None,
            settles_on: status::ROLLBACK_COMPLETE,
            operations: &[operation_type::ROLLBACK, operation_type::CREATE_STACK],
            deletion_time: true,
        },
        Row {
            // The same failure on an UPDATE: the stack has a stable state to go back to, so
            // the rollback puts the previous configuration back and the stack stays live.
            case: "a failed update, rolled back by the failure that owed it",
            stack: "rollback-ops-update",
            created: template(json!({"Param": parameter("/rollback-ops/update", "before")})),
            updated: Some(template_with_an_unsignalled_gate(
                json!({"Param": parameter("/rollback-ops/update", "after")}),
            )),
            requests_the_rollback: false,
            fails_again: None,
            settles_on: status::UPDATE_ROLLBACK_COMPLETE,
            operations: &[operation_type::ROLLBACK, operation_type::UPDATE_STACK],
            deletion_time: false,
        },
        Row {
            // The rollback a CALLER asks for, on a stack whose failed update kept its state.
            case: "a rollback RollbackStack asked for on an update that kept its failed state",
            stack: "rollback-ops-requested",
            created: template(json!({"Param": parameter("/rollback-ops/requested", "before")})),
            updated: Some(template_with_an_unsignalled_gate(
                json!({"Param": parameter("/rollback-ops/requested", "after")}),
            )),
            fails_again: None,
            requests_the_rollback: true,
            settles_on: status::UPDATE_ROLLBACK_COMPLETE,
            operations: &[operation_type::ROLLBACK, operation_type::UPDATE_STACK],
            deletion_time: false,
        },
        Row {
            // The same rollback on a stack that lived through TWO failed updates, the second
            // submitted to fix the first forward: what the rollback reverts is the attempt the
            // stack's failed status is of, which is the LAST one that failed.
            case: "a rollback asked for on the second of two failed updates",
            stack: "rollback-ops-refailed",
            created: template(json!({"Param": parameter("/rollback-ops/refailed", "before")})),
            updated: Some(template_with_an_unsignalled_gate(
                json!({"Param": parameter("/rollback-ops/refailed", "after")}),
            )),
            fails_again: Some(template_with_an_unsignalled_gate(
                json!({"Param": parameter("/rollback-ops/refailed", "again")}),
            )),
            requests_the_rollback: true,
            settles_on: status::UPDATE_ROLLBACK_COMPLETE,
            operations: &[operation_type::ROLLBACK, operation_type::UPDATE_STACK],
            deletion_time: false,
        },
        Row {
            // No rollback at all: the create that completed is the one operation reported.
            case: "a create that completed, which reverted nothing",
            stack: "rollback-ops-created",
            created: template(json!({"Param": parameter("/rollback-ops/created", "made")})),
            updated: None,
            requests_the_rollback: false,
            fails_again: None,
            settles_on: status::CREATE_COMPLETE,
            operations: &[operation_type::CREATE_STACK],
            deletion_time: false,
        },
        Row {
            // ...and an update that completed reports ITSELF alone, not the create before it:
            // what is reported is the attempt the stack last lived through.
            case: "an update that completed, which reverted nothing",
            stack: "rollback-ops-updated",
            created: template(json!({"Param": parameter("/rollback-ops/updated", "before")})),
            updated: Some(template(
                json!({"Param": parameter("/rollback-ops/updated", "after")}),
            )),
            requests_the_rollback: false,
            fails_again: None,
            settles_on: status::UPDATE_COMPLETE,
            operations: &[operation_type::UPDATE_STACK],
            deletion_time: false,
        },
    ]
}

/// The `(OperationType, OperationId)` pairs one response reports in `LastOperations`, in wire
/// order (newest first).
///
/// Read as PARALLEL member lists, exactly as the event readers of this target are: every entry
/// of `LastOperations` carries both members, and nothing else in a stack's summary members
/// reports either.
fn reported_operations(case: &str, body: &str) -> Vec<(String, String)> {
    let types = xml_texts(body, "OperationType");
    let ids = xml_texts(body, "OperationId");
    assert_eq!(
        types.len(),
        ids.len(),
        "case {case:?}: every LastOperations entry reports a type and an id, got {body}"
    );
    types.into_iter().zip(ids).collect()
}

/// The `OperationId` a call that opens a stack operation answered with.
fn opened_operation(case: &str, body: &str) -> String {
    let ids = xml_texts(body, "OperationId");
    assert_eq!(
        ids.len(),
        1,
        "case {case:?}: expected the call to answer its own operation id, got {body}"
    );
    ids.into_iter().next().unwrap_or_default()
}

/// The `LastOperations` pairs `ListStacks` reports for `stack`, which carries the same summary
/// members `DescribeStacks` does.
async fn listed_operations(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
) -> Vec<(String, String)> {
    let (code, body) = call(router, "ListStacks", &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListStacks must answer 200, got {code} {body}"
    );
    let names = xml_texts(&body, "StackName");
    assert_eq!(
        names,
        vec![stack.to_string()],
        "case {case:?}: expected the one stack under test to be summarised, got {body}"
    );
    reported_operations(case, &body)
}

#[tokio::test]
async fn a_rollback_is_reported_as_its_own_operation_ahead_of_the_one_it_reverted() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let (code, created) = create_stack(&router, row.stack, &row.created, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {created}"
        );
        // The id of the operation the stack's own attempt is: the create's, or the update's
        // for a row that goes on to update.
        let mut opened = opened_operation(case, &created);

        if let Some(updated) = &row.updated {
            let settled = settled_stack_status(case, &router, REGION, row.stack).await;
            assert_eq!(
                settled,
                status::CREATE_COMPLETE,
                "case {case:?}: expected the create to complete before the update, got \
                 {settled:?}"
            );
            let mut members = vec![
                member("StackName", row.stack),
                member("TemplateBody", updated),
            ];
            if row.requests_the_rollback {
                members.push(member("DisableRollback", "true"));
            }
            let (code, body) = call(&router, "UpdateStack", &members).await;
            assert_eq!(
                code, 200,
                "case {case:?}: UpdateStack must answer 200, got {code} {body}"
            );
            opened = opened_operation(case, &body);
        }

        // The rollback a CALLER asks for is opened on the stack the failed update left: its
        // failed state was kept, so the stack rests there until `RollbackStack` is called.
        if row.requests_the_rollback {
            let kept = settled_stack_status(case, &router, REGION, row.stack).await;
            assert_eq!(
                kept,
                status::UPDATE_FAILED,
                "case {case:?}: expected DisableRollback to keep the failed update, got \
                 {kept:?}"
            );
            // ...and a SECOND update, submitted to fix the first one forward and failing the
            // same way, is the attempt the stack's failed status is then of.
            if let Some(again) = &row.fails_again {
                let (code, body) = call(
                    &router,
                    "UpdateStack",
                    &[
                        member("StackName", row.stack),
                        member("TemplateBody", again),
                        member("DisableRollback", "true"),
                    ],
                )
                .await;
                assert_eq!(
                    code, 200,
                    "case {case:?}: the second UpdateStack must answer 200, got {code} {body}"
                );
                let refailed = opened_operation(case, &body);
                assert_ne!(
                    refailed, opened,
                    "case {case:?}: expected the second update to be its own operation, got \
                     {refailed}"
                );
                opened = refailed;
                let kept = settled_stack_status(case, &router, REGION, row.stack).await;
                assert_eq!(
                    kept,
                    status::UPDATE_FAILED,
                    "case {case:?}: expected the second update to keep its failed state too, \
                     got {kept:?}"
                );
            }
            let (code, body) =
                call(&router, "RollbackStack", &[member("StackName", row.stack)]).await;
            assert_eq!(
                code, 200,
                "case {case:?}: RollbackStack must answer 200, got {code} {body}"
            );
            let requested = opened_operation(case, &body);
            let described = describe_stack(&router, row.stack).await.1;
            let reported = reported_operations(case, &described);
            assert_eq!(
                reported.first().map(|(_, id)| id.as_str()),
                Some(requested.as_str()),
                "case {case:?}: expected the stack to report the rollback under the id \
                 RollbackStack answered ({requested}), got {reported:?}"
            );
        }

        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled, row.settles_on,
            "case {case:?}: expected the stack to settle on {}, got {settled:?}",
            row.settles_on
        );

        let (code, described) = describe_stack(&router, row.stack).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks must answer 200, got {code} {described}"
        );
        let reported = reported_operations(case, &described);
        let types: Vec<&str> = reported.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(
            types, row.operations,
            "case {case:?}: expected LastOperations {:?}, got {reported:?}",
            row.operations
        );
        // Each entry is a discrete operation, so each carries an id of its own...
        let mut ids: Vec<&str> = reported.iter().map(|(_, id)| id.as_str()).collect();
        assert!(
            ids.iter().all(|id| !id.is_empty()),
            "case {case:?}: every operation carries an id, got {reported:?}"
        );
        ids.sort_unstable();
        let distinct = ids.len();
        ids.dedup();
        assert_eq!(
            ids.len(),
            distinct,
            "case {case:?}: each operation has its own id, got {reported:?}"
        );
        // ...and the OLDEST entry is the operation the call under test opened: the rollback
        // ahead of it is the one that reverted exactly that operation.
        assert_eq!(
            reported.last().map(|(_, id)| id.as_str()),
            Some(opened.as_str()),
            "case {case:?}: expected the reverted operation to be the one the call opened \
             ({opened}), got {reported:?}"
        );

        // "The time the stack was deleted": set for the stack whose rollback disposed of its
        // resources, and for no stack that still holds them.
        let deletion_time = crate::stack_lifecycle::xml_text(&described, "DeletionTime");
        assert_eq!(
            deletion_time.is_some(),
            row.deletion_time,
            "case {case:?}: expected a DeletionTime: {}, got {deletion_time:?}",
            row.deletion_time
        );
        if let Some(reported_at) = &deletion_time {
            assert!(
                is_iso8601_instant(reported_at),
                "case {case:?}: expected the instant the stack was disposed of, got \
                 {reported_at:?}"
            );
        }

        // The two readers of one stack's summary members must agree about all of it.
        let listed = listed_operations(case, &router, row.stack).await;
        assert_eq!(
            listed, reported,
            "case {case:?}: expected ListStacks to report the same operations as \
             DescribeStacks ({reported:?}), got {listed:?}"
        );
    }
}
